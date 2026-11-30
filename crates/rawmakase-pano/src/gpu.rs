//! The stitch's pixels on the GPU (`remap.wgsl`): for a band, each camera's
//! region of its frame is uploaded and one dispatch adds the camera's
//! weighted samples to the band's running sums, which are read back and
//! divided by their weights. The regions are the CPU form's
//! ([`regions`](crate::render::regions)), so both read the same parts of the
//! frames, and [`band_cpu`](crate::render::band_cpu) is the reference this is
//! tested against. Any device error fails the band, and the stitch renders it
//! and the rest on the CPU instead.
//!
//! The device is the stitch's own, opened as previews open theirs, from
//! the caller's [`Options`](rawmakase_engine::develop::gpu::Options): no
//! software adapter, no OpenGL.

use crate::projection::Projection;
use crate::render::{Camera, Canvas, Region};
use crate::seams::Share;
use anyhow::{Context, Result, bail, ensure};
use rawmakase_cancel::Cancel;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use wgpu::util::DeviceExt;

/// The most a band may take on the device, its sums and their readback copy
/// included: the budget previews keep to.
const BUDGET: u64 = 1 << 30;

pub(crate) struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    layout: wgpu::BindGroupLayout,
    pipeline: wgpu::ComputePipeline,
    pub(crate) name: String,
}

impl Gpu {
    /// A device of the stitch's own, opened as `options` say, as previews
    /// open theirs ([`open`](rawmakase_engine::develop::gpu::open)); an error
    /// when no hardware compute adapter is there.
    pub(crate) fn new(options: &rawmakase_engine::develop::gpu::Options) -> Result<Self> {
        let (device, queue, info) =
            rawmakase_engine::develop::gpu::open(options, "RAWmakase panorama")?;
        let validation = device.push_error_scope(wgpu::ErrorFilter::Validation);
        let shader = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Panorama remap"),
            source: wgpu::ShaderSource::Wgsl(include_str!("remap.wgsl").into()),
        });
        let entry = |binding, ty| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::COMPUTE,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Panorama remap"),
            entries: &[
                entry(0, wgpu::BufferBindingType::Uniform),
                entry(1, wgpu::BufferBindingType::Storage { read_only: true }),
                entry(2, wgpu::BufferBindingType::Storage { read_only: false }),
                entry(3, wgpu::BufferBindingType::Storage { read_only: true }),
            ],
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Panorama remap"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let pipeline = device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
            label: Some("Panorama remap"),
            layout: Some(&pipeline_layout),
            module: &shader,
            entry_point: Some("main"),
            compilation_options: Default::default(),
            cache: None,
        });
        if let Some(error) = pollster::block_on(validation.pop()) {
            bail!("{error}");
        }
        Ok(Self {
            device,
            queue,
            layout,
            pipeline,
            name: info.name,
        })
    }

    /// [`band_cpu`](crate::render::band_cpu) on the device.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn band(
        &self,
        canvas: &Canvas,
        cameras: &[Camera<'_>],
        shares: &[Share],
        regions: &[Option<Region>],
        y0: u32,
        rows: u32,
        cancel: Cancel<'_>,
    ) -> Result<(Vec<[f32; 3]>, Vec<u8>)> {
        let width = canvas.size[0];
        let pixels = u64::from(width) * u64::from(rows);
        let sums_bytes = pixels * 16;
        let region_bytes: u64 = regions
            .iter()
            .flatten()
            .map(|r| r.pixels.len() as u64 * 12)
            .sum();
        let limits = self.device.limits();
        ensure!(
            2 * sums_bytes + region_bytes <= BUDGET
                && sums_bytes <= limits.max_storage_buffer_binding_size
                && regions
                    .iter()
                    .flatten()
                    .all(|r| r.pixels.len() as u64 * 12 <= limits.max_storage_buffer_binding_size),
            "The band exceeds the GPU's memory budget"
        );
        let groups = [width.div_ceil(16), rows.div_ceil(16)];
        ensure!(
            groups
                .iter()
                .all(|g| *g <= limits.max_compute_workgroups_per_dimension),
            "The band exceeds the GPU's dispatch limits"
        );
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);
        let result = self.dispatch(
            canvas, cameras, shares, regions, y0, rows, groups, sums_bytes, cancel,
        );
        let memory = pollster::block_on(allocation.pop());
        let internal = pollster::block_on(internal.pop());
        let validation = pollster::block_on(validation.pop());
        if let Some(error) = memory.or(internal).or(validation) {
            bail!("{error}");
        }
        result
    }

    #[allow(clippy::too_many_arguments)]
    fn dispatch(
        &self,
        canvas: &Canvas,
        cameras: &[Camera<'_>],
        shares: &[Share],
        regions: &[Option<Region>],
        y0: u32,
        rows: u32,
        groups: [u32; 2],
        sums_bytes: u64,
        cancel: Cancel<'_>,
    ) -> Result<(Vec<[f32; 3]>, Vec<u8>)> {
        // Buffers start zeroed.
        let sums = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Panorama sums"),
            size: sums_bytes,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            mapped_at_creation: false,
        });
        let staging = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("Panorama readback"),
            size: sums_bytes,
            usage: wgpu::BufferUsages::MAP_READ | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let mut encoder = self
            .device
            .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                label: Some("Panorama band"),
            });
        for ((camera, region), share) in cameras.iter().zip(regions).zip(shares) {
            let Some(region) = region else { continue };
            let (cells, values) = share.rows(y0, rows);
            // A buffer can't be empty: an empty box reads none of it.
            let values = if values.is_empty() { vec![0.] } else { values };
            let params = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Panorama camera"),
                    contents: &params(canvas, camera, region, cells, y0, rows),
                    usage: wgpu::BufferUsages::UNIFORM,
                });
            let share = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Panorama share"),
                    contents: bytemuck::cast_slice(&values),
                    usage: wgpu::BufferUsages::STORAGE,
                });
            let samples = self
                .device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("Panorama region"),
                    contents: bytemuck::cast_slice(&region.pixels),
                    usage: wgpu::BufferUsages::STORAGE,
                });
            let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some("Panorama camera"),
                layout: &self.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: params.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: samples.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: sums.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: share.as_entire_binding(),
                    },
                ],
            });
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Panorama camera"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&self.pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(groups[0], groups[1], 1);
        }
        encoder.copy_buffer_to_buffer(&sums, 0, &staging, 0, sums_bytes);
        let submission = self.queue.submit([encoder.finish()]);
        let (tx, rx) = mpsc::sync_channel(1);
        staging
            .slice(..)
            .map_async(wgpu::MapMode::Read, move |result| {
                let _ = tx.send(result);
            });
        wait(&self.device, submission, cancel)?;
        rx.recv_timeout(Duration::from_secs(1))
            .context("GPU readback timed out")??;
        let mapped = staging.slice(..).get_mapped_range()?;
        let sums: &[[f32; 4]] = bytemuck::cast_slice(&mapped);
        let mut pixels = Vec::with_capacity(sums.len());
        let mut coverage = Vec::with_capacity(sums.len());
        for s in sums {
            if s[3] > 0. {
                pixels.push([s[0] / s[3], s[1] / s[3], s[2] / s[3]]);
                coverage.push(255);
            } else {
                pixels.push([0.; 3]);
                coverage.push(0);
            }
        }
        drop(mapped);
        staging.unmap();
        Ok((pixels, coverage))
    }
}

/// Waits for `submission` in short slices, up to a minute, so a cancel is
/// seen while the GPU works.
fn wait(
    device: &wgpu::Device,
    submission: wgpu::SubmissionIndex,
    cancel: Cancel<'_>,
) -> Result<()> {
    const SLICE: Duration = Duration::from_millis(2);
    let deadline = Instant::now() + Duration::from_secs(60);
    loop {
        cancel.check("Stitch cancelled")?;
        match device.poll(wgpu::PollType::Wait {
            submission_index: Some(submission.clone()),
            timeout: Some(SLICE),
        }) {
            Ok(_) => return Ok(()),
            Err(wgpu::PollError::Timeout) if Instant::now() < deadline => {}
            Err(err) => return Err(err.into()),
        }
    }
}

/// The kernel's parameters for one camera (`Params` in `remap.wgsl`): nine
/// rows of four 32-bit values.
fn params(
    canvas: &Canvas,
    camera: &Camera<'_>,
    region: &Region,
    cells: [i64; 4],
    y0: u32,
    rows: u32,
) -> Vec<u8> {
    let projection: u32 = match canvas.projection {
        Projection::Spherical => 0,
        Projection::Cylindrical => 1,
        Projection::Perspective => 2,
    };
    let [uw, uh] = camera.upright();
    let lens = &canvas.lens;
    let r = camera.rotation;
    let mut out = Vec::with_capacity(144);
    for v in [canvas.size[0], y0, rows, projection] {
        out.extend(v.to_le_bytes());
    }
    let floats = |out: &mut Vec<u8>, vs: [f64; 4]| {
        for v in vs {
            out.extend((v as f32).to_le_bytes());
        }
    };
    floats(
        &mut out,
        [
            canvas.origin[0],
            canvas.origin[1],
            lens.focal,
            f64::from(camera.gain),
        ],
    );
    floats(
        &mut out,
        [lens.k[0], lens.k[1], lens.radius, f64::from(camera.turns)],
    );
    for v in [region.x, region.y, region.w, region.h] {
        out.extend((v as i32).to_le_bytes());
    }
    // The distortion's reach, as a distance in pixels (a large one for
    // none): past it a direction folds back into the frame.
    floats(
        &mut out,
        [
            f64::from(uw),
            f64::from(uh),
            (lens.reach() * lens.radius).min(1e30),
            0.,
        ],
    );
    for row in r {
        floats(&mut out, [row[0], row[1], row[2], 0.]);
    }
    for v in cells {
        out.extend((v as i32).to_le_bytes());
    }
    out
}
