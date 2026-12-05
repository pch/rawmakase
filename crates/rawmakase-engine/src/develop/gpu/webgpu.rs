//! Asynchronous WebGPU preview compute backend (`develop.wgsl`), built behind
//! the opt-in `webgpu` feature for browser (`wasm32-unknown-unknown`) hosts.
//!
//! Unlike the native synchronous [`super::Processor`], browser WebGPU adapter
//! creation, error scope checks, and staging buffer readbacks are asynchronous
//! JS promises and cannot block via `pollster::block_on` or `std::time::Instant`.
//! Callers fall back seamlessly to [`crate::develop::PreviewRenderer`] on CPU
//! whenever WebGPU is unavailable or returns `Ok(None)` / `Err(_)`.
use super::develop::{Developer, Variant};
use super::required_limits;
use crate::camera_data::CameraImage;
use crate::color::OutputSpace;
use crate::develop::{
    effects,
    pipeline::{
        Samples,
        pixel_params::{self, PixelParams},
        sample_region,
    },
    quality,
    sharpening::Sharpener,
    stage_cache::{SampleKey, StageCache},
};
use crate::model::recipe::Recipe;
use crate::rendered::Rendered;
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use wgpu::util::DeviceExt;

const GROUP: u32 = 256;

/// Asynchronous WebGPU compute processor for interactive browser previews.
pub struct WebGpuProcessor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    developer: Developer,
    cache: StageCache,
    adapter_name: String,
}

impl WebGpuProcessor {
    /// Opens a WebGPU compute device asynchronously. Returns an error cleanly
    /// when the browser or environment does not expose WebGPU or lacks a usable
    /// adapter, allowing callers to fall back to the CPU renderer.
    pub async fn try_open() -> Result<Self> {
        #[cfg(target_arch = "wasm32")]
        let backends = wgpu::Backends::BROWSER_WEBGPU;
        #[cfg(not(target_arch = "wasm32"))]
        let backends = wgpu::Backends::PRIMARY;

        ensure!(
            wgpu::Instance::enabled_backend_features().intersects(backends),
            "WebGPU backend is not enabled in this build"
        );
        let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
            backends,
            ..wgpu::InstanceDescriptor::new_without_display_handle()
        });
        let adapter = instance
            .request_adapter(&wgpu::RequestAdapterOptions {
                power_preference: wgpu::PowerPreference::HighPerformance,
                force_fallback_adapter: false,
                compatible_surface: None,
                ..Default::default()
            })
            .await
            .context("No WebGPU adapter available")?;
        let info = adapter.get_info();
        ensure!(
            info.device_type != wgpu::DeviceType::Cpu,
            "Software WebGPU adapter declined"
        );
        ensure!(
            info.backend != wgpu::Backend::Gl,
            "OpenGL/WebGL adapters are not used for compute"
        );
        let (device, queue) = adapter
            .request_device(&wgpu::DeviceDescriptor {
                label: Some("RAWmakase WebGPU compute"),
                required_limits: required_limits(&adapter),
                ..Default::default()
            })
            .await
            .context("Could not create WebGPU device")?;
        let developer = Developer::new(&device);
        let adapter_name = if info.name.is_empty() {
            format!("{:?}", info.backend)
        } else {
            info.name
        };
        Ok(Self {
            device,
            queue,
            developer,
            cache: StageCache::default(),
            adapter_name,
        })
    }

    /// Human-readable adapter name reported by WebGPU.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Releases cached sample buffers on the GPU (call when opening a new photo).
    pub fn clear_caches(&mut self) {
        self.developer.samples.clear();
        self.cache = StageCache::default();
    }

    /// Renders `image` with `recipe` via the WebGPU `develop.wgsl` compute pass,
    /// followed by CPU sharpening/grain/vignette finishing and optional resize to
    /// `max_edge`. Returns `Ok(None)` when the recipe or image dimensions fall
    /// outside the GPU port's coverage so the caller can fall back to the CPU
    /// reference renderer.
    pub async fn render_preview(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Result<Option<Rendered>> {
        cancel.check("Render superseded")?;
        let shown = recipe.as_rendered();
        let recipe = shown.as_ref();
        let checked = recipe.checked()?;
        let resolved = quality::resolve(image, &checked);
        let r = resolved.recipe.as_ref();
        if r.masks
            .iter()
            .any(crate::model::masks::MaskGroup::is_active)
            || r.hdr.enabled
        {
            return Ok(None);
        }
        let g = resolved.geometry;
        let source = resolved.source(image, None, cancel, None)?;
        let scale = image.photo_scale();
        let (toned, tonal_recipe) = quality::local_stage(
            &source.image,
            &source,
            r,
            scale,
            cancel,
            Some(&mut self.cache),
            None,
        )?;
        let region = [0, 0, g.width, g.height];
        let mut base = tonal_recipe.clone();
        base.sharpening = 0.;
        base.validate()?;

        let im = toned.source();
        let key = SampleKey::new(&toned, &base, &g, region, 0.);
        let samples = self.cache.samples.get_or_try(key, Samples::bytes, || {
            sample_region(im, &base, &g, region, 0., cancel)
        })?;
        let samples = crate::develop::pipeline::detail(
            &toned,
            &base,
            samples,
            None,
            Some(&mut self.cache),
            None,
            cancel,
        )?;
        let Some(mut params) = pixel_params::pixel_params(im, &base) else {
            return Ok(None);
        };
        params.space = OutputSpace::Srgb;
        if !params.set_masks(im, &base, None) {
            return Ok(None);
        }
        if !self.fits_develop(samples.width, samples.height, &params) {
            return Ok(None);
        }

        let mut out = self.develop_async(&samples, &params, cancel).await?;
        cancel.check("Render superseded")?;

        let sigma = Sharpener::new(r).sigma * scale;
        quality::sharpen_with_radius(&mut out, r, sigma, None, OutputSpace::Srgb, cancel)?;
        effects::spatial_finish_scaled(
            &mut out,
            r,
            [0, 0],
            [g.width, g.height],
            scale,
            OutputSpace::Srgb,
        );
        cancel.check("Render superseded")?;
        Ok(Some(quality::resize(out, max_edge)))
    }

    fn fits_develop(&self, w: u32, h: u32, params: &PixelParams) -> bool {
        let n = u64::from(w) * u64::from(h);
        if n == 0 {
            return false;
        }
        let limits = self.device.limits();
        n * 12 <= limits.max_storage_buffer_binding_size
            && n * 12 <= limits.max_buffer_size
            && (params.tables.len() as u64 * 4) <= limits.max_storage_buffer_binding_size
            && n * 44 <= 512 * 1024 * 1024
    }

    async fn develop_async(
        &mut self,
        samples: &Arc<Samples>,
        params: &PixelParams,
        cancel: Cancel<'_>,
    ) -> Result<Rendered> {
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);

        let n = samples.pixels.len() as u64;
        self.developer.upload(&self.device, samples);
        let (pixels, positions, output, staging) = {
            let u = &self.developer.samples[0];
            (
                u.pixels.clone(),
                u.positions.clone(),
                u.output.clone(),
                u.staging.clone(),
            )
        };
        let color = self.developer.input_buffer(&self.device, 4);
        let pipeline = self.developer.pipeline(&self.device, Variant::of(params));
        let params_buffer = self.developer.input(
            &self.device,
            &self.queue,
            0,
            bytemuck::cast_slice(&params.params),
        );
        let tables = self.developer.input(
            &self.device,
            &self.queue,
            1,
            bytemuck::cast_slice(&params.tables),
        );
        let weights = self.developer.input(
            &self.device,
            &self.queue,
            2,
            bytemuck::cast_slice(&params.weights),
        );
        let grid = self.developer.grid(&self.device, params.grid.as_ref());
        let groups = (n as u32).div_ceil(GROUP);
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        let (gx, gy) = (groups.min(max_wg), groups.div_ceil(groups.min(max_wg)));
        let size = self
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("WebGPU develop size"),
                contents: bytemuck::cast_slice(&[n as u32, gx, 0u32, 0u32]),
                usage: wgpu::BufferUsages::UNIFORM,
            });
        let entries: Vec<_> = [
            &pixels,
            &positions,
            &output,
            &params_buffer,
            &tables,
            &size,
            &weights,
            &grid,
            &color,
        ]
        .into_iter()
        .enumerate()
        .map(|(binding, buffer)| wgpu::BindGroupEntry {
            binding: binding as u32,
            resource: buffer.as_entire_binding(),
        })
        .collect();
        let group = self.device.create_bind_group(&wgpu::BindGroupDescriptor {
            label: Some("WebGPU develop bindings"),
            layout: &self.developer.layout,
            entries: &entries,
        });
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU develop pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        encoder.copy_buffer_to_buffer(&output, 0, &staging, 0, n * 12);
        self.queue.submit([encoder.finish()]);

        let memory_error = allocation.pop().await;
        let internal_error = internal.pop().await;
        let validation_error = validation.pop().await;
        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            self.developer.samples.clear();
            anyhow::bail!("{error}");
        }

        cancel.check("Render superseded")?;
        map_buffer_read(&self.device, &staging).await?;
        if cancel.is_cancelled() {
            staging.unmap();
            return Err(rawmakase_cancel::Cancelled::new("Render superseded").into());
        }
        let mapped = staging.slice(..).get_mapped_range()?;
        let out_pixels = bytemuck::cast_slice::<u8, [f32; 3]>(&mapped).to_vec();
        drop(mapped);
        staging.unmap();
        Ok(Rendered {
            width: samples.width,
            height: samples.height,
            pixels: out_pixels,
        })
    }
}

struct MapState {
    result: Option<std::result::Result<(), wgpu::BufferAsyncError>>,
    waker: Option<Waker>,
}

struct MapFuture<'a> {
    #[cfg_attr(target_arch = "wasm32", allow(dead_code))]
    device: &'a wgpu::Device,
    state: Arc<Mutex<MapState>>,
}

impl Future for MapFuture<'_> {
    type Output = std::result::Result<(), wgpu::BufferAsyncError>;

    fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
        #[cfg(not(target_arch = "wasm32"))]
        let _ = self.device.poll(wgpu::PollType::Poll);

        let mut guard = self.state.lock().expect("WebGPU map state poisoned");
        if let Some(result) = guard.result.take() {
            Poll::Ready(result)
        } else {
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

async fn map_buffer_read(device: &wgpu::Device, buffer: &wgpu::Buffer) -> Result<()> {
    let state = Arc::new(Mutex::new(MapState {
        result: None,
        waker: None,
    }));
    let cb_state = Arc::clone(&state);
    buffer.slice(..).map_async(wgpu::MapMode::Read, move |res| {
        let mut guard = cb_state.lock().expect("WebGPU map state poisoned");
        guard.result = Some(res);
        if let Some(waker) = guard.waker.take() {
            waker.wake();
        }
    });
    MapFuture { device, state }
        .await
        .context("WebGPU staging buffer map failed")
}
