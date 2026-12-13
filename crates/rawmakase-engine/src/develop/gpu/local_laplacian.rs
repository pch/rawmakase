//! GPU batched local Laplacian filter for [`crate::develop::local_tone::MapBase`].
//!
//! Computes the exact same multiscale local Laplacian pyramid as
//! `local_tone::laplacian_filter` (both `laplacian_base` with `sym = false` and
//! `laplacian_base_sym` with `sym = true`) in a single GPU compute submission:
//! all reference levels `0..count` are remapped and downsampled in 3D workgroups,
//! and bottom-up collapse evaluates only the at-most-two reference levels bracketing
//! `gauss[l][x, y]` in registers.

use super::uniforms::LocalLaplacianParams;
use anyhow::{Context, Result};
use std::sync::mpsc;
use std::time::Duration;

const STEP: f32 = 0.5;
const INV_STEP: f32 = 1.0 / STEP;
const NEG_HALF_INV_SIGMA2: f32 = -0.5
    / (crate::develop::local_tone::LAPLACIAN_SIGMA * crate::develop::local_tone::LAPLACIAN_SIGMA);

struct Buffers {
    gauss: wgpu::Buffer,
    remapped: wgpu::Buffer,
    scratch: wgpu::Buffer,
    ping: wgpu::Buffer,
    pong: wgpu::Buffer,
    readback: wgpu::Buffer,
    uniforms: wgpu::Buffer,
    /// Cached bind groups for each distinct `(buf0, buf1, buf2, buf3)` role:
    /// 0: gauss down_h (`gauss -> scratch`)
    /// 1: gauss down_v (`scratch -> gauss`)
    /// 2: remap (`gauss -> remapped`)
    /// 3: remapped down_h (`remapped -> scratch`)
    /// 4: remapped down_v (`scratch -> remapped`)
    /// 5: collapse initial (`gauss, remapped, gauss -> pong`)
    /// 6: collapse pong->ping (`gauss, remapped, pong -> ping`)
    /// 7: collapse ping->pong (`gauss, remapped, ping -> pong`)
    groups: [wgpu::BindGroup; 8],
}

pub(super) struct LocalLaplacian {
    layout: wgpu::BindGroupLayout,
    remap: wgpu::ComputePipeline,
    down_h: wgpu::ComputePipeline,
    down_v: wgpu::ComputePipeline,
    collapse: wgpu::ComputePipeline,
    uniform_align: u32,
    buffers: Option<Buffers>,
}

impl LocalLaplacian {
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
        let uniform_size =
            wgpu::BufferSize::new(std::mem::size_of::<LocalLaplacianParams>() as u64);
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Local Laplacian bindings"),
            entries: &[
                storage(0, true),
                storage(1, true),
                storage(2, true),
                storage(3, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Uniform,
                        has_dynamic_offset: true,
                        min_binding_size: uniform_size,
                    },
                    count: None,
                },
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Local Laplacian pipeline layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Local Laplacian shader"),
            source: wgpu::ShaderSource::Wgsl(include_str!("local_laplacian.wgsl").into()),
        });
        let pipeline = |entry| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let min_align = device.limits().min_uniform_buffer_offset_alignment.max(1);
        let uniform_align =
            (std::mem::size_of::<LocalLaplacianParams>() as u32).next_multiple_of(min_align);
        Self {
            layout,
            remap: pipeline("remap"),
            down_h: pipeline("down_h"),
            down_v: pipeline("down_v"),
            collapse: pipeline("collapse_level"),
            uniform_align,
            buffers: None,
        }
    }

    pub(super) fn clear_buffers(&mut self) -> bool {
        self.buffers.take().is_some()
    }

    #[allow(clippy::too_many_arguments)]
    fn ensure_buffers(
        &mut self,
        device: &wgpu::Device,
        gauss_bytes: u64,
        remapped_bytes: u64,
        scratch_bytes: u64,
        plane_bytes: u64,
        uniform_bytes: u64,
    ) {
        let fits = self.buffers.as_ref().is_some_and(|b| {
            b.gauss.size() >= gauss_bytes
                && b.remapped.size() >= remapped_bytes
                && b.scratch.size() >= scratch_bytes
                && b.ping.size() >= plane_bytes
                && b.pong.size() >= plane_bytes
                && b.readback.size() >= plane_bytes
                && b.uniforms.size() >= uniform_bytes
        });
        if !fits {
            // Preserve existing buffers that already fit so a slightly higher `count`
            // only reallocates the buffers that actually grew, and drop replaced ones
            // before allocating to avoid doubling peak VRAM.
            let prev = self.buffers.take();
            let reuse_or =
                |old: Option<wgpu::Buffer>, need: u64, label: &str, usage: wgpu::BufferUsages| {
                    if let Some(b) = old
                        && b.size() >= need
                    {
                        return b;
                    }
                    device.create_buffer(&wgpu::BufferDescriptor {
                        label: Some(label),
                        size: need.next_multiple_of(4).max(16),
                        usage,
                        mapped_at_creation: false,
                    })
                };
            let (p_gauss, p_rem, p_scr, p_ping, p_pong, p_rb, p_uni) = match prev {
                Some(b) => (
                    Some(b.gauss),
                    Some(b.remapped),
                    Some(b.scratch),
                    Some(b.ping),
                    Some(b.pong),
                    Some(b.readback),
                    Some(b.uniforms),
                ),
                None => (None, None, None, None, None, None, None),
            };
            let rw = wgpu::BufferUsages::STORAGE;
            let gauss = reuse_or(
                p_gauss,
                gauss_bytes,
                "Local Laplacian gauss",
                rw | wgpu::BufferUsages::COPY_DST,
            );
            let remapped = reuse_or(p_rem, remapped_bytes, "Local Laplacian remapped", rw);
            let scratch = reuse_or(p_scr, scratch_bytes, "Local Laplacian scratch", rw);
            let ping = reuse_or(
                p_ping,
                plane_bytes,
                "Local Laplacian ping",
                rw | wgpu::BufferUsages::COPY_SRC,
            );
            let pong = reuse_or(
                p_pong,
                plane_bytes,
                "Local Laplacian pong",
                rw | wgpu::BufferUsages::COPY_SRC,
            );
            let readback = reuse_or(
                p_rb,
                plane_bytes,
                "Local Laplacian readback",
                wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            );
            let uniforms = reuse_or(
                p_uni,
                uniform_bytes,
                "Local Laplacian uniforms",
                wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            );
            let uniform_binding = wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &uniforms,
                offset: 0,
                size: wgpu::BufferSize::new(std::mem::size_of::<LocalLaplacianParams>() as u64),
            });
            let make_group = |label: &str,
                              b0: &wgpu::Buffer,
                              b1: &wgpu::Buffer,
                              b2: &wgpu::Buffer,
                              b3: &wgpu::Buffer| {
                device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: b0.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: b1.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: b2.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: b3.as_entire_binding(),
                        },
                        wgpu::BindGroupEntry {
                            binding: 4,
                            resource: uniform_binding.clone(),
                        },
                    ],
                })
            };
            // Bindings 1 and 2 are unused by `remap`/`down_h`/`down_v`; bind non-aliasing
            // read-only buffers (`ping`/`pong`) so wgpu's hazard tracker sees no conflict.
            let groups = [
                make_group("LL gauss down_h", &gauss, &ping, &pong, &scratch),
                make_group("LL gauss down_v", &scratch, &ping, &pong, &gauss),
                make_group("LL remap", &gauss, &ping, &pong, &remapped),
                make_group("LL remapped down_h", &remapped, &ping, &pong, &scratch),
                make_group("LL remapped down_v", &scratch, &ping, &pong, &remapped),
                make_group("LL collapse init", &gauss, &remapped, &gauss, &pong),
                make_group("LL collapse pong->ping", &gauss, &remapped, &pong, &ping),
                make_group("LL collapse ping->pong", &gauss, &remapped, &ping, &pong),
            ];
            self.buffers = Some(Buffers {
                gauss,
                remapped,
                scratch,
                ping,
                pong,
                readback,
                uniforms,
                groups,
            });
        }
    }

    /// Runs `laplacian_filter(logs, w, h, levels, sym)` on the GPU. Returns `Ok(None)` if
    /// the problem exceeds device limits so the caller can fall back to CPU transparently.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn run(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        shared_with_surface: bool,
        logs: &[f32],
        w: usize,
        h: usize,
        levels: usize,
        sym: bool,
    ) -> Result<Option<Vec<f32>>> {
        if w == 0 || h == 0 || levels == 0 || logs.len() != w * h {
            return Ok(Some(logs.to_vec()));
        }
        let (lo, hi) = logs
            .iter()
            .copied()
            .filter(|v| v.is_finite())
            .fold((f32::INFINITY, f32::NEG_INFINITY), |(lo, hi), v| {
                (lo.min(v), hi.max(v))
            });
        if !lo.is_finite() || !hi.is_finite() || hi <= lo {
            return Ok(Some(logs.to_vec()));
        }
        let first = (lo / STEP).floor() * STEP;
        let count = (((hi - first) / STEP).ceil().clamp(0., 256.) as usize).saturating_add(1);

        // Compute pyramid dimensions and per-level offsets within one slice.
        let mut dims = Vec::with_capacity(levels + 1);
        let mut offs = Vec::with_capacity(levels + 1);
        let (mut cw, mut ch) = (w as u32, h as u32);
        let mut slice_len = 0u64;
        for _ in 0..=levels {
            dims.push((cw, ch));
            offs.push(slice_len as u32);
            slice_len += cw as u64 * ch as u64;
            cw = cw.div_ceil(2);
            ch = ch.div_ceil(2);
        }

        let limits = device.limits();
        let max_binding = limits
            .max_storage_buffer_binding_size
            .min(limits.max_buffer_size);
        let max_wg = limits.max_compute_workgroups_per_dimension;
        let plane_elems = w as u64 * h as u64;
        let gauss_bytes = slice_len * 4;
        let remapped_bytes = count as u64 * slice_len * 4;
        let scratch_elems = dims[1].0 as u64 * dims[0].1 as u64;
        let scratch_bytes = count as u64 * scratch_elems * 4;
        let plane_bytes = plane_elems * 4;
        if count as u32 > max_wg
            || (w as u32).div_ceil(16) > max_wg
            || (h as u32).div_ceil(16) > max_wg
            || remapped_bytes > max_binding
            || scratch_bytes > max_binding
            || gauss_bytes > max_binding
            || plane_bytes > max_binding
            || slice_len * count as u64 > u32::MAX as u64
        {
            return Ok(None);
        }

        // Build the dynamic uniform table for every dispatch in one contiguous upload.
        let total_dispatches = levels * 2 + 1 + levels * 2 + levels;
        let align = self.uniform_align as usize;
        let mut uniform_bytes = vec![0u8; total_dispatches * align];
        let mut slot = 0usize;
        let mut push_u = |p: LocalLaplacianParams| -> u32 {
            let off = slot * align;
            let bytes = bytemuck::bytes_of(&p);
            uniform_bytes[off..off + bytes.len()].copy_from_slice(bytes);
            slot += 1;
            off as u32
        };

        let sym_u = sym as u32;
        let base_params = LocalLaplacianParams {
            sym: sym_u,
            first,
            step: STEP,
            inv_step: INV_STEP,
            neg_half_inv_sigma2: NEG_HALF_INV_SIGMA2,
            ..Default::default()
        };

        let mut gauss_down_offs = Vec::with_capacity(levels);
        for l in 0..levels {
            let (sw, sh) = dims[l];
            let (dw, dh) = dims[l + 1];
            let h_off = push_u(LocalLaplacianParams {
                src_w: sw,
                src_h: sh,
                dst_w: dw,
                dst_h: sh,
                src_off: offs[l],
                dst_off: 0,
                src_stride: 0,
                dst_stride: 0,
                count: 1,
                ..base_params
            });
            let v_off = push_u(LocalLaplacianParams {
                src_w: dw,
                src_h: sh,
                dst_w: dw,
                dst_h: dh,
                src_off: 0,
                dst_off: offs[l + 1],
                src_stride: 0,
                dst_stride: 0,
                count: 1,
                ..base_params
            });
            gauss_down_offs.push((h_off, v_off));
        }

        let remap_off = push_u(LocalLaplacianParams {
            src_w: w as u32,
            src_h: h as u32,
            dst_w: w as u32,
            dst_h: h as u32,
            src_off: 0,
            dst_off: 0,
            src_stride: 0,
            dst_stride: slice_len as u32,
            count: count as u32,
            ..base_params
        });

        let mut rem_down_offs = Vec::with_capacity(levels);
        for l in 0..levels {
            let (sw, sh) = dims[l];
            let (dw, dh) = dims[l + 1];
            let scr_stride = dw * sh;
            let h_off = push_u(LocalLaplacianParams {
                src_w: sw,
                src_h: sh,
                dst_w: dw,
                dst_h: sh,
                src_off: offs[l],
                dst_off: 0,
                src_stride: slice_len as u32,
                dst_stride: scr_stride,
                count: count as u32,
                ..base_params
            });
            let v_off = push_u(LocalLaplacianParams {
                src_w: dw,
                src_h: sh,
                dst_w: dw,
                dst_h: dh,
                src_off: 0,
                dst_off: offs[l + 1],
                src_stride: scr_stride,
                dst_stride: slice_len as u32,
                count: count as u32,
                ..base_params
            });
            rem_down_offs.push((h_off, v_off));
        }

        let mut collapse_offs = Vec::with_capacity(levels);
        for (step, l) in (0..levels).rev().enumerate() {
            let (dw, dh) = dims[l];
            let (sw, sh) = dims[l + 1];
            let c_off = push_u(LocalLaplacianParams {
                src_w: sw,
                src_h: sh,
                dst_w: dw,
                dst_h: dh,
                src_off: offs[l + 1],
                dst_off: offs[l],
                src_stride: slice_len as u32,
                dst_stride: 0,
                aux_off: if step == 0 { offs[levels] } else { 0 },
                count: count as u32,
                ..base_params
            });
            collapse_offs.push((step, l, c_off));
        }

        self.ensure_buffers(
            device,
            gauss_bytes,
            remapped_bytes,
            scratch_bytes,
            plane_bytes,
            uniform_bytes.len() as u64,
        );
        let buffers = self.buffers.as_ref().expect("initialized above");
        queue.write_buffer(&buffers.gauss, 0, bytemuck::cast_slice(logs));
        queue.write_buffer(&buffers.uniforms, 0, &uniform_bytes);

        let mut encoder = device.create_command_encoder(&wgpu::CommandEncoderDescriptor {
            label: Some("Local Laplacian"),
        });
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Local Laplacian pass"),
                timestamp_writes: None,
            });
            // 1. Gaussian pyramid of `logs`.
            for (l, &(h_off, v_off)) in gauss_down_offs.iter().enumerate() {
                let (_, sh) = dims[l];
                let (dw, dh) = dims[l + 1];
                pass.set_pipeline(&self.down_h);
                pass.set_bind_group(0, &buffers.groups[0], &[h_off]);
                pass.dispatch_workgroups(dw.div_ceil(16), sh.div_ceil(16), 1);
                pass.set_pipeline(&self.down_v);
                pass.set_bind_group(0, &buffers.groups[1], &[v_off]);
                pass.dispatch_workgroups(dw.div_ceil(16), dh.div_ceil(16), 1);
            }
            // 2. Remap `logs` about all `count` reference levels.
            pass.set_pipeline(&self.remap);
            pass.set_bind_group(0, &buffers.groups[2], &[remap_off]);
            pass.dispatch_workgroups(
                (w as u32).div_ceil(16),
                (h as u32).div_ceil(16),
                count as u32,
            );
            // 3. Downsample all `count` remapped pyramids.
            for (l, &(h_off, v_off)) in rem_down_offs.iter().enumerate() {
                let (_, sh) = dims[l];
                let (dw, dh) = dims[l + 1];
                pass.set_pipeline(&self.down_h);
                pass.set_bind_group(0, &buffers.groups[3], &[h_off]);
                pass.dispatch_workgroups(dw.div_ceil(16), sh.div_ceil(16), count as u32);
                pass.set_pipeline(&self.down_v);
                pass.set_bind_group(0, &buffers.groups[4], &[v_off]);
                pass.dispatch_workgroups(dw.div_ceil(16), dh.div_ceil(16), count as u32);
            }
            // 4. Bottom-up fused collapse.
            pass.set_pipeline(&self.collapse);
            for &(step, l, c_off) in &collapse_offs {
                let (dw, dh) = dims[l];
                let group = if step == 0 {
                    &buffers.groups[5]
                } else if step % 2 == 1 {
                    &buffers.groups[6]
                } else {
                    &buffers.groups[7]
                };
                pass.set_bind_group(0, group, &[c_off]);
                pass.dispatch_workgroups(dw.div_ceil(16), dh.div_ceil(16), 1);
            }
        }
        let final_buf = if (levels - 1).is_multiple_of(2) {
            &buffers.pong
        } else {
            &buffers.ping
        };
        encoder.copy_buffer_to_buffer(final_buf, 0, &buffers.readback, 0, plane_bytes);

        let submission = super::submit_on(queue, encoder, shared_with_surface);
        let (tx, rx) = mpsc::channel();
        buffers
            .readback
            .slice(..plane_bytes)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        let poll = super::wait_on(device, submission, shared_with_surface);
        let mapped: Result<()> = poll.map_err(anyhow::Error::from).and_then(|_| {
            rx.recv_timeout(Duration::from_secs(1))
                .context("Local Laplacian GPU readback timed out")??;
            Ok(())
        });
        if let Err(err) = mapped {
            buffers.readback.unmap();
            return Err(err);
        }
        let out = {
            let bytes = buffers.readback.slice(..plane_bytes).get_mapped_range()?;
            bytemuck::cast_slice::<u8, f32>(&bytes).to_vec()
        };
        buffers.readback.unmap();
        Ok(Some(out))
    }
}
