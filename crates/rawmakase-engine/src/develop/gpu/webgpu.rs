//! Asynchronous WebGPU preview compute backend (`develop.wgsl` + `present.wgsl`),
//! built behind the opt-in `webgpu` feature for browser (`wasm32-unknown-unknown`) hosts.
//!
//! Runs the full preview finish on the GPU in a single command submission:
//! - [`RetouchCache`] caches color/luminance noise reduction once per photo so
//!   `ImageKey` stays stable across slider drags (hitting `StageCache`, `Pyramid`,
//!   GPU sample uploads, and kept S1 camera-color buffers).
//! - [`Pyramid`] downscales once per photo so interactive drag renders process
//!   only the pixels needed for `max_edge`, avoiding full-size work and CPU Lanczos3
//!   downscaling.
//! - `develop.wgsl` runs the per-pixel color & tone pipeline with S1 camera-color
//!   caching (`Keep::Write` → `Keep::Read`).
//! - `present.wgsl` runs sharpening, grain, post-crop vignette, sRGB RGBA8 packing,
//!   and 256-bin Melissa RGB R/G/B histogram accumulation (from a paired ProPhoto
//!   develop pass, with corners outside the photo left out) on the GPU, cutting
//!   GPU→CPU readback by 3× (4 bytes/px RGBA8 instead of 12 bytes/px float32) and
//!   eliminating CPU sharpening, grain/vignette, and float→u8 conversion.
//! - Staging buffer maps and error scopes are awaited concurrently in a single
//!   browser GPU-process round-trip.
use super::develop::{Developer, Kept, Variant, prepare_kept, prepare_kept_paired, submitted};
use super::required_limits;
use super::uniforms::PresentParams;
use crate::camera_data::CameraImage;
use crate::color::OutputSpace;
use crate::develop::{
    Geometry,
    effects::{GrainField, PostCropVignette},
    pipeline::{
        Samples, footprint_spread,
        pixel_params::{self, PixelParams},
        sample_region,
    },
    pyramid::Pyramid,
    quality,
    retouch::RetouchCache,
    sharpening::Sharpener,
    stage_cache::{ImageKey, SampleKey, StageCache},
};
use crate::model::recipe::Recipe;
use crate::rendered::{ClipOverlay, ClipSide};
use anyhow::{Context, Result, ensure};
use rawmakase_cancel::Cancel;
use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex};
use std::task::{Context as TaskContext, Poll, Waker};
use wgpu::util::DeviceExt;

const GROUP: u32 = 256;
const HISTOGRAM_WORDS: u64 = 774;
const TARGET_SLOTS: usize = 2;
/// Matches desktop Develop's `CLIPPED_SHARE`: a channel clips visibly when more
/// than 0.1% of the photo's pixels clip.
const CLIPPED_SHARE: f32 = 0.001;

/// RAII guard that guarantees a mapped WebGPU staging buffer is always unmapped
/// even on early `?` returns, cancellation, or `get_mapped_range` errors.
struct MappedBuffer<'a>(&'a wgpu::Buffer);

impl Drop for MappedBuffer<'_> {
    fn drop(&mut self) {
        self.0.unmap();
    }
}

/// Controls optional passes on [`WebGpuProcessor::render_preview_rgba_with`].
#[derive(Clone, Copy, Debug)]
pub struct WebGpuRenderOptions {
    /// Compute 256-bin Melissa RGB + luma histograms (runs the paired ProPhoto pass).
    /// Setting this to `false` (when no clipping overlay is active) skips the second
    /// develop pass and histogram readback for faster interactive drags.
    pub include_histogram: bool,
    /// Clipping warning overlay painted onto the finished sRGB frame.
    pub clipping: ClipOverlay,
}

impl Default for WebGpuRenderOptions {
    fn default() -> Self {
        Self {
            include_histogram: true,
            clipping: ClipOverlay::NONE,
        }
    }
}

/// Finished sRGB RGBA8 frame and 256-bin histograms produced on WebGPU: Melissa RGB
/// for R/G/B (matching desktop Develop and `rawmakase-wasm`'s CPU fallback) and
/// Rec. 709 luma of the displayed sRGB RGBA8 pixels for `histogram_luma`.
pub struct WebGpuFrame {
    pub width: u32,
    pub height: u32,
    pub rgba: Vec<u8>,
    pub histogram_r: Vec<u32>,
    pub histogram_g: Vec<u32>,
    pub histogram_b: Vec<u32>,
    pub histogram_luma: Vec<u32>,
    pub clipped_highlights: bool,
    pub clipped_shadows: bool,
}

struct PlainReadback {
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging: wgpu::Buffer,
}

struct FinishTarget {
    width: u32,
    height: u32,
    row_bytes: u32,
    texture: wgpu::Texture,
    view: wgpu::TextureView,
    staging: wgpu::Buffer,
    plain: Option<PlainReadback>,
}

struct WebGpuPresenter {
    layout: wgpu::BindGroupLayout,
    blur_horizontal: wgpu::ComputePipeline,
    sharpen: wgpu::ComputePipeline,
    present: wgpu::ComputePipeline,
    scratch: Option<wgpu::Buffer>,
    /// The photo's ProPhoto render, which the histogram counts in Melissa RGB.
    judged: Option<wgpu::Buffer>,
    no_lut: wgpu::TextureView,
    lut_sampler: wgpu::Sampler,
    histogram: wgpu::Buffer,
    histogram_staging: wgpu::Buffer,
    stand_in_plain: wgpu::TextureView,
    targets: Vec<FinishTarget>,
}

impl WebGpuPresenter {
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
            label: Some("WebGPU present bindings"),
            entries: &[
                storage(0, false),
                storage(1, false),
                storage(2, true),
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
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Float { filterable: true },
                        view_dimension: wgpu::TextureViewDimension::D3,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(5, false),
                wgpu::BindGroupLayoutEntry {
                    binding: 6,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                storage(7, true),
                storage(8, true),
                wgpu::BindGroupLayoutEntry {
                    binding: 9,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::StorageTexture {
                        access: wgpu::StorageTextureAccess::WriteOnly,
                        format: wgpu::TextureFormat::Rgba8Unorm,
                        view_dimension: wgpu::TextureViewDimension::D2,
                    },
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 10,
                    visibility: wgpu::ShaderStages::COMPUTE,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
            ],
        });
        let source = include_str!("present.wgsl");
        let module = device.create_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("WebGPU present shader"),
            source: wgpu::ShaderSource::Wgsl(source.into()),
        });
        let pipeline_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("WebGPU present layout"),
            bind_group_layouts: &[Some(&layout)],
            immediate_size: 0,
        });
        let make_pipeline = |entry: &str| {
            device.create_compute_pipeline(&wgpu::ComputePipelineDescriptor {
                label: Some(entry),
                layout: Some(&pipeline_layout),
                module: &module,
                entry_point: Some(entry),
                compilation_options: Default::default(),
                cache: None,
            })
        };
        let histogram = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("WebGPU histogram"),
            size: HISTOGRAM_WORDS * 4,
            usage: wgpu::BufferUsages::STORAGE
                | wgpu::BufferUsages::COPY_SRC
                | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let histogram_staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("WebGPU histogram readback"),
            size: HISTOGRAM_WORDS * 4,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let no_lut = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("WebGPU empty monitor LUT"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D3,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::TEXTURE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        let lut_sampler = device.create_sampler(&wgpu::SamplerDescriptor {
            label: Some("WebGPU monitor LUT sampler"),
            mag_filter: wgpu::FilterMode::Linear,
            min_filter: wgpu::FilterMode::Linear,
            ..Default::default()
        });
        let stand_in_plain = device
            .create_texture(&wgpu::TextureDescriptor {
                label: Some("WebGPU stand-in plain"),
                size: wgpu::Extent3d {
                    width: 1,
                    height: 1,
                    depth_or_array_layers: 1,
                },
                mip_level_count: 1,
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format: wgpu::TextureFormat::Rgba8Unorm,
                usage: wgpu::TextureUsages::STORAGE_BINDING,
                view_formats: &[],
            })
            .create_view(&Default::default());
        Self {
            layout,
            blur_horizontal: make_pipeline("blur_horizontal"),
            sharpen: make_pipeline("sharpen"),
            present: make_pipeline("present"),
            scratch: None,
            judged: None,
            no_lut,
            lut_sampler,
            histogram,
            histogram_staging,
            stand_in_plain,
            targets: Vec::new(),
        }
    }

    fn ensure_scratch(&mut self, device: &wgpu::Device, pixels: u64) -> wgpu::Buffer {
        let needed = (pixels * 4).max(16);
        if self.scratch.as_ref().is_none_or(|b| b.size() < needed) {
            self.scratch = None;
            self.scratch = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("WebGPU sharpening blur"),
                size: needed,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        self.scratch.clone().expect("created above")
    }

    fn ensure_judged(&mut self, device: &wgpu::Device, pixels: u64) -> wgpu::Buffer {
        let needed = (pixels * 12).max(16);
        if self.judged.as_ref().is_none_or(|b| b.size() < needed) {
            self.judged = None;
            self.judged = Some(device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("WebGPU judged render"),
                size: needed,
                usage: wgpu::BufferUsages::STORAGE,
                mapped_at_creation: false,
            }));
        }
        self.judged.clone().expect("created above")
    }

    /// Acquires (or creates) a pooled RGBA8 output texture + aligned staging buffer
    /// for `(width, height)`, keeping both drag and full-preview sizes warm. When
    /// `need_plain` is true, also allocates a pre-overlay plain readback target so
    /// the luma histogram is counted from clean sRGB bytes rather than clipping marks.
    fn target(
        &mut self,
        device: &wgpu::Device,
        width: u32,
        height: u32,
        need_plain: bool,
    ) -> &FinishTarget {
        if let Some(i) = self
            .targets
            .iter()
            .position(|t| t.width == width && t.height == height)
        {
            let mut hit = self.targets.remove(i);
            if need_plain && hit.plain.is_none() {
                hit.plain = Some(Self::create_plain_readback(
                    device,
                    width,
                    height,
                    hit.row_bytes,
                ));
            }
            self.targets.insert(0, hit);
            return &self.targets[0];
        }
        self.targets.truncate(TARGET_SLOTS - 1);
        let row_bytes = (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("WebGPU preview RGBA8"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("WebGPU preview RGBA8 readback"),
            size: u64::from(row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let plain =
            need_plain.then(|| Self::create_plain_readback(device, width, height, row_bytes));
        self.targets.insert(
            0,
            FinishTarget {
                width,
                height,
                row_bytes,
                texture,
                view,
                staging,
                plain,
            },
        );
        &self.targets[0]
    }

    fn create_plain_readback(
        device: &wgpu::Device,
        width: u32,
        height: u32,
        row_bytes: u32,
    ) -> PlainReadback {
        let texture = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("WebGPU preview plain RGBA8"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
        });
        let view = texture.create_view(&Default::default());
        let staging = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("WebGPU preview plain RGBA8 readback"),
            size: u64::from(row_bytes) * u64::from(height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        PlainReadback {
            texture,
            view,
            staging,
        }
    }

    fn clear_targets(&mut self) {
        self.targets.clear();
        self.scratch = None;
        self.judged = None;
    }
}

/// Asynchronous WebGPU compute processor for interactive browser previews.
pub struct WebGpuProcessor {
    device: wgpu::Device,
    queue: wgpu::Queue,
    developer: Developer,
    presenter: WebGpuPresenter,
    kept: Vec<Kept>,
    retouch: RetouchCache,
    pyramid: Option<Pyramid>,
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
        let presenter = WebGpuPresenter::new(&device);
        let adapter_name = if info.name.is_empty() {
            format!("{:?}", info.backend)
        } else {
            info.name
        };
        Ok(Self {
            device,
            queue,
            developer,
            presenter,
            kept: Vec::new(),
            retouch: RetouchCache::default(),
            pyramid: None,
            cache: StageCache::default(),
            adapter_name,
        })
    }

    /// Human-readable adapter name reported by WebGPU.
    pub fn adapter_name(&self) -> &str {
        &self.adapter_name
    }

    /// Releases cached sample buffers, pyramid levels, and retouch state on photo change.
    pub fn clear_caches(&mut self) {
        self.developer.samples.clear();
        self.kept.clear();
        self.presenter.clear_targets();
        self.retouch = RetouchCache::default();
        self.pyramid = None;
        self.cache = StageCache::default();
    }

    /// Renders `image` with `recipe` at `max_edge` directly to sRGB RGBA8 + histograms
    /// via `develop.wgsl` + `present.wgsl` in one WebGPU submission.
    ///
    /// Returns `Ok(None)` when the recipe or dimensions fall outside GPU coverage so
    /// the caller can fall back seamlessly to the CPU reference renderer.
    pub async fn render_preview_rgba(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        cancel: Cancel<'_>,
    ) -> Result<Option<WebGpuFrame>> {
        self.render_preview_rgba_with(
            image,
            recipe,
            max_edge,
            WebGpuRenderOptions::default(),
            cancel,
        )
        .await
    }

    /// Renders `image` with `recipe` at `max_edge` directly to sRGB RGBA8 using
    /// caller-selected histogram and clipping options.
    ///
    /// When `options.include_histogram` is `false` and no clipping overlay is active,
    /// the paired ProPhoto develop pass and histogram readback are skipped so live
    /// interactive drags perform half the GPU compute work.
    pub async fn render_preview_rgba_with(
        &mut self,
        image: &CameraImage,
        recipe: &Recipe,
        max_edge: u32,
        options: WebGpuRenderOptions,
        cancel: Cancel<'_>,
    ) -> Result<Option<WebGpuFrame>> {
        cancel.check("Render superseded")?;
        let shown = recipe.as_rendered();
        let recipe = shown.as_ref();
        let checked = recipe.checked()?;
        let resolved = quality::resolve(image, &checked);
        let r = resolved.recipe.as_ref();
        if crate::develop::masks::active_masks(
            &r.masks,
            &crate::develop::filters::ResolvedFilters::none(),
        )
        .next()
        .is_some()
            || r.hdr.enabled
        {
            return Ok(None);
        }

        // Reject dimensions outside GPU limits BEFORE running CPU retouch, pyramid,
        // local_stage, or sample_region so large full-res exports fall back without
        // populating or leaking hundreds of MB of CPU caches inside `WebGpuProcessor`.
        let full_g = resolved.geometry;
        let full_long = full_g.width.max(full_g.height);
        let size = quality::output_size(full_g.width, full_g.height, max_edge);
        if !self.fits_dimensions(size.0, size.1) {
            return Ok(None);
        }

        // Reuse cached color/luminance NR so ImageKey stays stable across slider moves.
        let source = resolved.source(image, None, cancel, Some(&mut self.retouch))?;
        let target_long = size.0.max(size.1);

        // Select the smallest pyramid level that still provides >= 1 source pixel per output pixel.
        let level = if target_long < full_long {
            let needed = target_long as f32 * source.image.width.max(source.image.height) as f32
                / full_long as f32;
            let source_key = ImageKey::cpu(&source.image);
            let pyramid = match &mut self.pyramid {
                Some(p) if *p.source() == source_key => p,
                slot => slot.insert(Pyramid::new(&source.image)),
            };
            pyramid.level_for(&source.image, needed)
        } else {
            source.image.clone()
        };

        let full_src_long = source.image.width.max(source.image.height).max(1) as f32;
        let level_scale =
            level.width.max(level.height) as f32 / full_src_long * source.image.photo_scale();
        let mut g = Geometry::new(&level, r, 0);
        let footprint = (g.width.max(g.height) as f32 / target_long.max(1) as f32).max(1.);
        (g.width, g.height) = size;
        let scale = level_scale / footprint;
        let spread = footprint_spread(footprint);

        let (toned, tonal_recipe) = quality::local_stage(
            &level,
            &source,
            r,
            level_scale,
            cancel,
            Some(&mut self.cache),
            None,
        )?;
        let region = [0, 0, size.0, size.1];
        let mut base = tonal_recipe.clone();
        base.sharpening = 0.;
        base.validate()?;

        let im = toned.source();
        let key = SampleKey::new(&toned, &base, &g, region, spread);
        let samples = self.cache.samples.get_or_try(key, Samples::bytes, || {
            sample_region(im, &base, &g, region, spread, cancel)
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
        params.set_vignette(
            &base,
            crate::develop::effects::VignetteFrame::whole(size.0, size.1),
        );
        if !params.set_masks(im, &base, None) {
            return Ok(None);
        }
        if !self.fits_dimensions(samples.width, samples.height) || !self.fits_tables(&params) {
            return Ok(None);
        }

        let frame = self
            .develop_and_present_async(&samples, &params, r, scale, options, cancel)
            .await?;
        Ok(Some(frame))
    }

    fn fits_dimensions(&self, w: u32, h: u32) -> bool {
        let n = u64::from(w) * u64::from(h);
        if n == 0 {
            return false;
        }
        let limits = self.device.limits();
        w <= limits.max_texture_dimension_2d
            && h <= limits.max_texture_dimension_2d
            && n * 12 <= limits.max_storage_buffer_binding_size
            && n * 12 <= limits.max_buffer_size
            && n * 44 <= 512 * 1024 * 1024
    }

    fn fits_tables(&self, params: &PixelParams) -> bool {
        let limits = self.device.limits();
        (params.tables_len() as u64 * 4) <= limits.max_storage_buffer_binding_size
    }

    async fn develop_and_present_async(
        &mut self,
        samples: &Arc<Samples>,
        params: &PixelParams,
        recipe: &Recipe,
        scale: f32,
        options: WebGpuRenderOptions,
        cancel: Cancel<'_>,
    ) -> Result<WebGpuFrame> {
        let validation = self.device.push_error_scope(wgpu::ErrorFilter::Validation);
        let internal = self.device.push_error_scope(wgpu::ErrorFilter::Internal);
        let allocation = self.device.push_error_scope(wgpu::ErrorFilter::OutOfMemory);

        let need_judged = options.include_histogram || options.clipping.any();
        let width = samples.width;
        let height = samples.height;
        let n = samples.pixels.len() as u64;

        self.developer.upload(&self.device, samples);
        let (pixels, positions, output) = {
            let u = &self.developer.samples[0];
            (u.pixels.clone(), u.positions.clone(), u.output.clone())
        };

        let (keep_mode, kept_color) =
            prepare_kept(&self.device, &mut self.kept, &pixels, &positions, params, n);
        let color = kept_color.unwrap_or_else(|| self.developer.input_buffer(&self.device, 4));
        let pipeline = self
            .developer
            .pipeline(&self.device, Variant::of_in(params, params.space));
        let judged_setup = need_judged.then(|| {
            let (paired_mode, paired_color) =
                prepare_kept_paired(&self.kept, &pixels, &positions, params, n);
            let paired_color =
                paired_color.unwrap_or_else(|| self.developer.input_buffer(&self.device, 4));
            let prophoto_pipeline = self
                .developer
                .pipeline(&self.device, Variant::of_in(params, OutputSpace::ProPhoto));
            let judged_buf = self.presenter.ensure_judged(&self.device, n);
            (prophoto_pipeline, judged_buf, paired_mode, paired_color)
        });
        let params_buffer = self.developer.input(
            &self.device,
            &self.queue,
            0,
            bytemuck::cast_slice(&params.params),
        );
        let tables = self
            .developer
            .upload_tables(&self.device, &self.queue, params);
        let weights = self
            .developer
            .upload_weights(&self.device, &self.queue, &params.weights);
        let grid = self
            .developer
            .grid(&self.device, &self.queue, params.grid.as_ref());
        let groups = (n as u32).div_ceil(GROUP);
        let max_wg = self.device.limits().max_compute_workgroups_per_dimension;
        let (gx, gy) = (groups.min(max_wg), groups.div_ceil(groups.min(max_wg)));
        let make_develop_group =
            |label: &str, out: &wgpu::Buffer, mode: u32, kept_buf: &wgpu::Buffer| {
                let size_buf = self
                    .device
                    .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                        label: Some("WebGPU develop size"),
                        contents: bytemuck::cast_slice(&[n as u32, gx, mode, 0u32]),
                        usage: wgpu::BufferUsages::UNIFORM,
                    });
                let entries: Vec<_> = [
                    &pixels,
                    &positions,
                    out,
                    &params_buffer,
                    &tables,
                    &size_buf,
                    &weights,
                    &grid,
                    kept_buf,
                ]
                .into_iter()
                .enumerate()
                .map(|(binding, buffer)| wgpu::BindGroupEntry {
                    binding: binding as u32,
                    resource: buffer.as_entire_binding(),
                })
                .collect();
                self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some(label),
                    layout: &self.developer.layout,
                    entries: &entries,
                })
            };
        let develop_group =
            make_develop_group("WebGPU develop bindings", &output, keep_mode, &color);
        let judged_pass = judged_setup.map(
            |(prophoto_pipeline, judged_buf, paired_mode, paired_color)| {
                let group = make_develop_group(
                    "WebGPU judged develop bindings",
                    &judged_buf,
                    paired_mode,
                    &paired_color,
                );
                (prophoto_pipeline, judged_buf, group)
            },
        );

        // Present pass setup (sharpening + grain + vignette + RGBA8 + optional Melissa RGB histogram)
        let sharpen = recipe.sharpening != 0.;
        let sharpener = Sharpener::new(recipe);
        let sigma = sharpener.sigma * scale;
        let (radius, sharpen_weights) = if sharpen {
            quality::gaussian(sigma)
        } else {
            (0, vec![1.0f32])
        };
        let sharpen_weights_buf =
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("WebGPU sharpening weights"),
                    contents: bytemuck::cast_slice(&sharpen_weights),
                    usage: wgpu::BufferUsages::STORAGE,
                });
        let scratch = self.presenter.ensure_scratch(&self.device, n);
        let e = &recipe.effects;
        let has_effects = e.grain != 0. || PostCropVignette::is_paint_overlay_active(e);
        let vignette = PostCropVignette::paint_overlay(e, [width, height]);
        let grain = GrainField::new(e, width.max(height) as f32 / scale.max(1e-4));
        let need_plain_luma = options.include_histogram && options.clipping.any();
        let make_present_uniform = |output_space: OutputSpace,
                                    count: bool,
                                    judge: bool,
                                    clipping: u32,
                                    write_plain: bool| {
            let values = PresentParams {
                width,
                height,
                crop_x: 0,
                crop_y: 0,
                crop_w: width,
                crop_h: height,
                radius: radius as u32,
                sharpen: sharpen as u32,
                amount: recipe.sharpening * sharpener.gain,
                threshold: sharpener.threshold,
                clipping,
                lut_size: 0,
                origin_x: 0,
                origin_y: 0,
                full_w: width,
                full_h: height,
                scale,
                grain: grain.amount,
                grain_cell: grain.cell,
                grain_coarse: grain.coarse,
                grain_seed: grain.seed,
                vignette: vignette.map_or(0., |v| v.amount),
                vignette_style: vignette.map_or(0, |v| v.style.code() as u32),
                vignette_highlights: vignette.map_or(0., |v| v.highlights),
                vignette_scale_x: vignette.map_or(1., |v| v.scale[0]),
                vignette_scale_y: vignette.map_or(1., |v| v.scale[1]),
                vignette_power: vignette.map_or(2., |v| v.power),
                vignette_midpoint: vignette.map_or(0., |v| v.midpoint),
                vignette_feather: vignette.map_or(1., |v| v.feather),
                effects: has_effects as u32,
                count: count as u32,
                halo: sharpener.halo,
                dark: sharpener.dark,
                grain_fine: grain.fine,
                output_space: Variant::output_space_code(output_space),
                view: 0,
                view_cutoff: 0.,
                write_plain: write_plain as u32,
                judge: judge as u32,
                high_cutoff: ClipSide::Highlights.romm_cutoff(),
                low_cutoff: ClipSide::Shadows.romm_cutoff(),
                ..Default::default()
            };
            self.device
                .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                    label: Some("WebGPU present parameters"),
                    contents: bytemuck::bytes_of(&values),
                    usage: wgpu::BufferUsages::UNIFORM,
                })
        };

        let (row_bytes, target_texture, target_view, rgba_staging, plain_target) = {
            let target = self
                .presenter
                .target(&self.device, width, height, need_plain_luma);
            let plain = need_plain_luma.then(|| {
                let p = target
                    .plain
                    .as_ref()
                    .expect("allocated for need_plain_luma");
                (p.texture.clone(), p.view.clone(), p.staging.clone())
            });
            (
                target.row_bytes,
                target.texture.clone(),
                target.view.clone(),
                target.staging.clone(),
                plain,
            )
        };
        let make_present_group = |label: &str,
                                  source: &wgpu::Buffer,
                                  uniform: &wgpu::Buffer,
                                  judged_buf: &wgpu::Buffer,
                                  plain_view: &wgpu::TextureView| {
            self.device.create_bind_group(&wgpu::BindGroupDescriptor {
                label: Some(label),
                layout: &self.presenter.layout,
                entries: &[
                    wgpu::BindGroupEntry {
                        binding: 0,
                        resource: source.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 1,
                        resource: scratch.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 2,
                        resource: sharpen_weights_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 3,
                        resource: uniform.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 4,
                        resource: wgpu::BindingResource::TextureView(&self.presenter.no_lut),
                    },
                    wgpu::BindGroupEntry {
                        binding: 5,
                        resource: self.presenter.histogram.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 6,
                        resource: wgpu::BindingResource::TextureView(&target_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 7,
                        resource: positions.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 8,
                        resource: judged_buf.as_entire_binding(),
                    },
                    wgpu::BindGroupEntry {
                        binding: 9,
                        resource: wgpu::BindingResource::TextureView(plain_view),
                    },
                    wgpu::BindGroupEntry {
                        binding: 10,
                        resource: wgpu::BindingResource::Sampler(&self.presenter.lut_sampler),
                    },
                ],
            })
        };
        let present_uniform = make_present_uniform(
            params.space,
            options.include_histogram,
            need_judged,
            options.clipping.shader_flags(),
            need_plain_luma,
        );
        let present_judged_buf = judged_pass.as_ref().map_or(&positions, |(_, buf, _)| buf);
        let present_plain_view = plain_target
            .as_ref()
            .map_or(&self.presenter.stand_in_plain, |(_, view, _)| view);
        let present_group = make_present_group(
            "WebGPU present bindings",
            &output,
            &present_uniform,
            present_judged_buf,
            present_plain_view,
        );
        let judged_sharpen_group = (sharpen && need_judged).then(|| {
            let (_, judged_buf, _) = judged_pass.as_ref().expect("need_judged is true");
            let uniform = make_present_uniform(OutputSpace::ProPhoto, false, false, 0, false);
            // Bind `positions` at binding 8 so `judged` is not aliased across rw/ro bindings.
            make_present_group(
                "WebGPU judged sharpen bindings",
                judged_buf,
                &uniform,
                &positions,
                &self.presenter.stand_in_plain,
            )
        });

        // Encode develop + sharpen + present + RGBA8/(optional)histogram readbacks in ONE submission.
        let mut encoder = self.device.create_command_encoder(&Default::default());
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU develop pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipeline);
            pass.set_bind_group(0, &develop_group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        if let Some((prophoto_pipeline, _, prophoto_develop_group)) = &judged_pass {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU judged develop pass"),
                timestamp_writes: None,
            });
            pass.set_pipeline(prophoto_pipeline);
            pass.set_bind_group(0, prophoto_develop_group, &[]);
            pass.dispatch_workgroups(gx, gy, 1);
        }
        if sharpen {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU sharpen pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &present_group, &[]);
            pass.set_pipeline(&self.presenter.blur_horizontal);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            pass.set_pipeline(&self.presenter.sharpen);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        }
        if let Some(judged_sharpen_group) = &judged_sharpen_group {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU judged sharpen pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, judged_sharpen_group, &[]);
            pass.set_pipeline(&self.presenter.blur_horizontal);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
            pass.set_pipeline(&self.presenter.sharpen);
            pass.dispatch_workgroups(width.div_ceil(16), height.div_ceil(16), 1);
        }
        if options.include_histogram {
            encoder.clear_buffer(&self.presenter.histogram, 0, None);
        }
        {
            let mut pass = encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("WebGPU present pass"),
                timestamp_writes: None,
            });
            pass.set_bind_group(0, &present_group, &[]);
            pass.set_pipeline(&self.presenter.present);
            // Each workgroup finishes a 64x64 tile (16x16 threads × 4x4 pixels per thread).
            pass.dispatch_workgroups(width.div_ceil(64), height.div_ceil(64), 1);
        }
        encoder.copy_texture_to_buffer(
            target_texture.as_image_copy(),
            wgpu::TexelCopyBufferInfo {
                buffer: &rgba_staging,
                layout: wgpu::TexelCopyBufferLayout {
                    offset: 0,
                    bytes_per_row: Some(row_bytes),
                    rows_per_image: None,
                },
            },
            target_texture.size(),
        );
        if let Some((plain_tex, _, plain_staging)) = &plain_target {
            encoder.copy_texture_to_buffer(
                plain_tex.as_image_copy(),
                wgpu::TexelCopyBufferInfo {
                    buffer: plain_staging,
                    layout: wgpu::TexelCopyBufferLayout {
                        offset: 0,
                        bytes_per_row: Some(row_bytes),
                        rows_per_image: None,
                    },
                },
                plain_tex.size(),
            );
        }
        if options.include_histogram {
            encoder.copy_buffer_to_buffer(
                &self.presenter.histogram,
                0,
                &self.presenter.histogram_staging,
                0,
                HISTOGRAM_WORDS * 4,
            );
        }
        self.queue.submit([encoder.finish()]);
        submitted(&mut self.kept);

        // Initiate buffer maps immediately and await GPU promises concurrently
        // so we pay 1 browser IPC round-trip instead of sequential ones.
        let rgba_map = start_map_read(&self.device, &rgba_staging);
        let (memory_error, internal_error, validation_error, rgba_res, hist_res, plain_res) =
            if let Some((_, _, plain_staging)) = &plain_target {
                let hist_map = start_map_read(&self.device, &self.presenter.histogram_staging);
                let plain_map = start_map_read(&self.device, plain_staging);
                let (m, i, v, r, (h, p)) = join5(
                    allocation.pop(),
                    internal.pop(),
                    validation.pop(),
                    rgba_map,
                    join2(hist_map, plain_map),
                )
                .await;
                (m, i, v, r, Some(h), Some(p))
            } else if options.include_histogram {
                let hist_map = start_map_read(&self.device, &self.presenter.histogram_staging);
                let (m, i, v, r, h) = join5(
                    allocation.pop(),
                    internal.pop(),
                    validation.pop(),
                    rgba_map,
                    hist_map,
                )
                .await;
                (m, i, v, r, Some(h), None)
            } else {
                let (m, i, v, r, _) = join5(
                    allocation.pop(),
                    internal.pop(),
                    validation.pop(),
                    rgba_map,
                    std::future::ready(()),
                )
                .await;
                (m, i, v, r, None, None)
            };

        // Guard every successfully mapped staging buffer so any error or cancellation
        // unmaps it before returning (preventing persistent "Buffer is already mapped").
        // Use lazy `.then(...)` so `MappedBuffer` is never constructed (and dropped)
        // for buffers that were not mapped.
        let _rgba_guard = rgba_res.is_ok().then(|| MappedBuffer(&rgba_staging));
        let _hist_guard = hist_res
            .as_ref()
            .is_some_and(Result::is_ok)
            .then(|| MappedBuffer(&self.presenter.histogram_staging));
        let _plain_guard = plain_target.as_ref().and_then(|(_, _, buf)| {
            plain_res
                .as_ref()
                .is_some_and(Result::is_ok)
                .then(|| MappedBuffer(buf))
        });

        if let Some(error) = memory_error.or(internal_error).or(validation_error) {
            drop(_plain_guard);
            drop(_hist_guard);
            drop(_rgba_guard);
            self.clear_caches();
            anyhow::bail!("{error}");
        }
        rgba_res.context("WebGPU RGBA8 staging map failed")?;
        if let Some(Err(err)) = hist_res {
            return Err(err).context("WebGPU histogram staging map failed");
        }
        if let Some(Err(err)) = plain_res {
            return Err(err).context("WebGPU plain RGBA8 staging map failed");
        }
        if cancel.is_cancelled() {
            return Err(rawmakase_cancel::Cancelled::new("Render superseded").into());
        }

        // Unpack aligned RGBA8 rows and optionally tally integer luma bins from clean sRGB bytes.
        let row_unpadded = (width * 4) as usize;
        let row_padded = row_bytes as usize;
        let mut rgba = vec![0u8; row_unpadded * height as usize];
        let mut histogram_luma = if options.include_histogram {
            vec![0u32; 256]
        } else {
            Vec::new()
        };
        {
            let mapped = rgba_staging.slice(..).get_mapped_range()?;
            let tally_from_shown = options.include_histogram && plain_target.is_none();
            for y in 0..height as usize {
                let src = &mapped[y * row_padded..y * row_padded + row_unpadded];
                let dst = &mut rgba[y * row_unpadded..(y + 1) * row_unpadded];
                dst.copy_from_slice(src);
                if tally_from_shown {
                    for px in src.as_chunks::<4>().0 {
                        let luma = ((54u32 * u32::from(px[0])
                            + 183u32 * u32::from(px[1])
                            + 19u32 * u32::from(px[2])
                            + 128)
                            >> 8) as usize;
                        histogram_luma[luma.min(255)] += 1;
                    }
                }
            }
        }
        if let Some((_, _, plain_staging)) = &plain_target {
            let mapped = plain_staging.slice(..).get_mapped_range()?;
            for y in 0..height as usize {
                let src = &mapped[y * row_padded..y * row_padded + row_unpadded];
                for px in src.as_chunks::<4>().0 {
                    let luma = ((54u32 * u32::from(px[0])
                        + 183u32 * u32::from(px[1])
                        + 19u32 * u32::from(px[2])
                        + 128)
                        >> 8) as usize;
                    histogram_luma[luma.min(255)] += 1;
                }
            }
        }

        let (histogram_r, histogram_g, histogram_b, clipped_highlights, clipped_shadows) =
            if options.include_histogram {
                let mapped = self
                    .presenter
                    .histogram_staging
                    .slice(..)
                    .get_mapped_range()?;
                let words = bytemuck::cast_slice::<u8, u32>(&mapped);
                let total = words[0..256].iter().copied().sum::<u32>().max(1) as f32;
                let clips_visibly = |slice: &[u32]| {
                    slice
                        .iter()
                        .any(|&count| count as f32 / total > CLIPPED_SHARE)
                };
                (
                    words[0..256].to_vec(),
                    words[256..512].to_vec(),
                    words[512..768].to_vec(),
                    clips_visibly(&words[768..771]),
                    clips_visibly(&words[771..774]),
                )
            } else {
                (Vec::new(), Vec::new(), Vec::new(), false, false)
            };

        Ok(WebGpuFrame {
            width,
            height,
            rgba,
            histogram_r,
            histogram_g,
            histogram_b,
            histogram_luma,
            clipped_highlights,
            clipped_shadows,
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
        let _ = self.device.poll(wgpu::PollType::wait_indefinitely());

        let mut guard = self.state.lock().expect("WebGPU map state poisoned");
        if let Some(result) = guard.result.take() {
            Poll::Ready(result)
        } else {
            guard.waker = Some(cx.waker().clone());
            Poll::Pending
        }
    }
}

fn start_map_read<'a>(device: &'a wgpu::Device, buffer: &wgpu::Buffer) -> MapFuture<'a> {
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
}

/// Polls 2 futures concurrently without requiring an external `futures` crate.
async fn join2<F1, F2>(f1: F1, f2: F2) -> (F1::Output, F2::Output)
where
    F1: Future,
    F2: Future,
{
    struct Join2<F1: Future, F2: Future> {
        f1: Pin<Box<F1>>,
        f2: Pin<Box<F2>>,
        o1: Option<F1::Output>,
        o2: Option<F2::Output>,
    }
    impl<F1: Future, F2: Future> Unpin for Join2<F1, F2> {}
    impl<F1, F2> Future for Join2<F1, F2>
    where
        F1: Future,
        F2: Future,
    {
        type Output = (F1::Output, F2::Output);

        fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
            let this = self.get_mut();
            if this.o1.is_none()
                && let Poll::Ready(v) = this.f1.as_mut().poll(cx)
            {
                this.o1 = Some(v);
            }
            if this.o2.is_none()
                && let Poll::Ready(v) = this.f2.as_mut().poll(cx)
            {
                this.o2 = Some(v);
            }
            if this.o1.is_some() && this.o2.is_some() {
                Poll::Ready((this.o1.take().unwrap(), this.o2.take().unwrap()))
            } else {
                Poll::Pending
            }
        }
    }
    Join2 {
        f1: Box::pin(f1),
        f2: Box::pin(f2),
        o1: None,
        o2: None,
    }
    .await
}

/// Polls 5 futures concurrently without requiring an external `futures` crate.
async fn join5<F1, F2, F3, F4, F5>(
    f1: F1,
    f2: F2,
    f3: F3,
    f4: F4,
    f5: F5,
) -> (F1::Output, F2::Output, F3::Output, F4::Output, F5::Output)
where
    F1: Future,
    F2: Future,
    F3: Future,
    F4: Future,
    F5: Future,
{
    struct Join5<F1: Future, F2: Future, F3: Future, F4: Future, F5: Future> {
        f1: Pin<Box<F1>>,
        f2: Pin<Box<F2>>,
        f3: Pin<Box<F3>>,
        f4: Pin<Box<F4>>,
        f5: Pin<Box<F5>>,
        o1: Option<F1::Output>,
        o2: Option<F2::Output>,
        o3: Option<F3::Output>,
        o4: Option<F4::Output>,
        o5: Option<F5::Output>,
    }
    impl<F1: Future, F2: Future, F3: Future, F4: Future, F5: Future> Unpin
        for Join5<F1, F2, F3, F4, F5>
    {
    }
    impl<F1, F2, F3, F4, F5> Future for Join5<F1, F2, F3, F4, F5>
    where
        F1: Future,
        F2: Future,
        F3: Future,
        F4: Future,
        F5: Future,
    {
        type Output = (F1::Output, F2::Output, F3::Output, F4::Output, F5::Output);

        fn poll(self: Pin<&mut Self>, cx: &mut TaskContext<'_>) -> Poll<Self::Output> {
            let this = self.get_mut();
            if this.o1.is_none()
                && let Poll::Ready(v) = this.f1.as_mut().poll(cx)
            {
                this.o1 = Some(v);
            }
            if this.o2.is_none()
                && let Poll::Ready(v) = this.f2.as_mut().poll(cx)
            {
                this.o2 = Some(v);
            }
            if this.o3.is_none()
                && let Poll::Ready(v) = this.f3.as_mut().poll(cx)
            {
                this.o3 = Some(v);
            }
            if this.o4.is_none()
                && let Poll::Ready(v) = this.f4.as_mut().poll(cx)
            {
                this.o4 = Some(v);
            }
            if this.o5.is_none()
                && let Poll::Ready(v) = this.f5.as_mut().poll(cx)
            {
                this.o5 = Some(v);
            }
            if this.o1.is_some()
                && this.o2.is_some()
                && this.o3.is_some()
                && this.o4.is_some()
                && this.o5.is_some()
            {
                Poll::Ready((
                    this.o1.take().unwrap(),
                    this.o2.take().unwrap(),
                    this.o3.take().unwrap(),
                    this.o4.take().unwrap(),
                    this.o5.take().unwrap(),
                ))
            } else {
                Poll::Pending
            }
        }
    }
    Join5 {
        f1: Box::pin(f1),
        f2: Box::pin(f2),
        f3: Box::pin(f3),
        f4: Box::pin(f4),
        f5: Box::pin(f5),
        o1: None,
        o2: None,
        o3: None,
        o4: None,
        o5: None,
    }
    .await
}

#[cfg(all(test, not(target_arch = "wasm32")))]
mod tests {
    use super::*;
    use crate::camera_data::{CameraImage, Metadata};

    #[test]
    fn webgpu_develop_and_present_produces_valid_rgba_and_histograms_across_drag_and_commit() {
        let mut gpu = match pollster::block_on(WebGpuProcessor::try_open()) {
            Ok(gpu) => gpu,
            Err(_) => return, // Headless CI runners without a GPU skip gracefully.
        };
        let (w, h) = (320u32, 240u32);
        let pixels: Vec<[f32; 3]> = (0..(w * h) as usize)
            .map(|i| {
                let x = (i as u32 % w) as f32 / w as f32;
                let y = (i as u32 / w) as f32 / h as f32;
                [0.05 + 0.7 * x, 0.05 + 0.6 * y, 0.1 + 0.5 * (1. - x)]
            })
            .collect();
        let image = CameraImage {
            width: w,
            height: h,
            pixels: pixels.into(),
            metadata: Metadata {
                width: w,
                height: h,
                matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
                wb: [1.; 3],
                ..Default::default()
            },
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
            recovered: Default::default(),
        };
        let image = quality::with_recovered(image, Cancel::NEVER).unwrap();
        let mut recipe = Recipe::with_profiles(&image.metadata, &[]);
        recipe.sharpening = 0.4;
        recipe.effects.grain = 0.2;
        recipe.effects.vignette = -0.15;

        // First full-size render (Keep::Write), then a drag render (Pyramid), then a 2nd full render (Keep::Read).
        let f1 = pollster::block_on(gpu.render_preview_rgba(&image, &recipe, 1600, Cancel::NEVER))
            .unwrap()
            .expect("WebGPU should render standard SDR recipe");
        assert_eq!((f1.width, f1.height), (w, h));
        assert_eq!(f1.rgba.len(), (w * h * 4) as usize);
        assert_eq!(f1.histogram_r.iter().sum::<u32>(), w * h);
        assert_eq!(f1.histogram_luma.iter().sum::<u32>(), w * h);

        // Verify the WebGPU histogram is counted in Melissa RGB (not zeroed or sRGB).
        let crate::develop::quality::Output::Pixels(_, judged) =
            crate::develop::PreviewRenderer::default()
                .render_to(&image, &recipe, 1600, None, Cancel::NEVER, None)
                .unwrap()
        else {
            panic!("CPU render should return pixels");
        };
        for (c, (actual, expected)) in [&f1.histogram_r, &f1.histogram_g, &f1.histogram_b]
            .into_iter()
            .zip(&judged.histogram.bins)
            .enumerate()
        {
            let mut cdf_diff = 0i64;
            let mut max_cdf_diff = 0u64;
            for (&a, &e) in actual.iter().zip(expected) {
                cdf_diff += i64::from(a) - i64::from(e);
                max_cdf_diff = max_cdf_diff.max(cdf_diff.unsigned_abs());
            }
            assert!(
                max_cdf_diff <= u64::from(w * h) / 200 + 4,
                "channel {c}: Melissa histogram CDF diverged by {max_cdf_diff}"
            );
        }

        recipe.exposure = 0.6;
        let f_drag =
            pollster::block_on(gpu.render_preview_rgba(&image, &recipe, 160, Cancel::NEVER))
                .unwrap()
                .expect("WebGPU drag render");
        assert_eq!((f_drag.width, f_drag.height), (160, 120));
        assert_eq!(f_drag.rgba.len(), 160 * 120 * 4);
        assert_eq!(f_drag.histogram_r.iter().sum::<u32>(), 160 * 120);

        recipe.exposure = 0.8;
        let f2 = pollster::block_on(gpu.render_preview_rgba(&image, &recipe, 1600, Cancel::NEVER))
            .unwrap()
            .expect("WebGPU second full render (Keep::Read)");
        assert_eq!((f2.width, f2.height), (w, h));
        assert_ne!(f1.rgba, f2.rgba);

        // Fast drag mode skips the paired ProPhoto pass and histogram readback.
        let f_fast = pollster::block_on(gpu.render_preview_rgba_with(
            &image,
            &recipe,
            160,
            WebGpuRenderOptions {
                include_histogram: false,
                clipping: ClipOverlay::NONE,
            },
            Cancel::NEVER,
        ))
        .unwrap()
        .expect("WebGPU fast drag render without histogram");
        assert_eq!((f_fast.width, f_fast.height), (160, 120));
        assert_eq!(f_fast.rgba.len(), 160 * 120 * 4);
        assert!(f_fast.histogram_r.is_empty());
        assert!(f_fast.histogram_luma.is_empty());

        // Highlight clipping overlay marks overexposed pixels red without corrupting histogram_luma.
        recipe.exposure = 4.0;
        let f_plain_hi = pollster::block_on(gpu.render_preview_rgba_with(
            &image,
            &recipe,
            160,
            WebGpuRenderOptions {
                include_histogram: true,
                clipping: ClipOverlay::NONE,
            },
            Cancel::NEVER,
        ))
        .unwrap()
        .expect("WebGPU unclipped high-exposure render");
        let f_clip = pollster::block_on(gpu.render_preview_rgba_with(
            &image,
            &recipe,
            160,
            WebGpuRenderOptions {
                include_histogram: true,
                clipping: ClipOverlay {
                    highlights: true,
                    shadows: false,
                },
            },
            Cancel::NEVER,
        ))
        .unwrap()
        .expect("WebGPU clipping overlay render");
        assert!(f_clip.clipped_highlights);
        assert_eq!(
            f_clip.histogram_luma, f_plain_hi.histogram_luma,
            "Clipping overlay colors must not corrupt histogram_luma"
        );
        assert!(
            f_clip
                .rgba
                .as_chunks::<4>()
                .0
                .iter()
                .any(|px| px[0] == 255 && px[1] == 40 && px[2] == 40),
            "Expected red highlight clipping warning pixels on WebGPU"
        );
    }
}
