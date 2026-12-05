//! Dedicated `CAMetalLayer`-backed Develop viewport presenter and offscreen
//! RGBA8 snapshot readback.
//!
//! On macOS, startup opens two fresh Metal `wgpu::Adapter` / `wgpu::Device`
//! handles with [`rawmakase_engine::develop::gpu::required_limits`], verifies
//! their `MTLDevice::registryID()` matches, and hands the dedicated compute
//! device to `AppCore::bootstrap` via `RenderBackend::GpuDedicatedDevice`.
//! Finished [`rawmakase_engine::develop::gpu::TextureLease`] frames are imported zero-copy via
//! `wgpu_hal::metal::Device::texture_from_raw` and pinned across blit completion
//! via `Queue::on_submitted_work_done`. If split setup fails or registry IDs
//! diverge, startup cleanly falls back to `RenderBackend::GpuShared` (guarded
//! by `gpu::reconfiguring_surface()`) or `RenderBackend::Cpu`.
use crate::RmViewportConfig;
use crate::images::OwnedPixels;
use rawmakase_app::app::develop::preview_coordinator::PreviewCoordinator;
use rawmakase_app::app::worker::{PreviewSurface, RenderBackend};
use std::ffi::c_void;
use std::sync::Arc;

#[cfg(target_os = "macos")]
mod macos_impl {
    use super::*;
    use anyhow::{Context, Result};
    use bytemuck::{Pod, Zeroable};
    use objc2::Message;
    use objc2::rc::Retained;
    use objc2::runtime::ProtocolObject;
    use objc2_core_foundation::CFRetained;
    use objc2_core_graphics::{CGColorSpace, kCGColorSpaceExtendedSRGB, kCGColorSpaceSRGB};
    use objc2_metal::{MTLDevice, MTLTextureType};
    use objc2_quartz_core::CAMetalLayer;
    use rawmakase_app::app::worker::SharedGpuDevice;
    use rawmakase_engine::develop::gpu::{TextureLease, WeakTextureId};
    use std::collections::HashMap;
    use std::time::Duration;

    /// Neutral dark viewport matte matching `design::Tone::DEEP` (15 / 255).
    const MATTE_SRGB: f32 = 15.0 / 255.0;

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(crate) enum ColorMode {
        SdrManaged,
        SdrDeviceRgb,
        HdrExtendedSrgb,
    }

    impl ColorMode {
        fn format(self) -> wgpu::TextureFormat {
            match self {
                Self::SdrManaged | Self::SdrDeviceRgb => wgpu::TextureFormat::Bgra8Unorm,
                Self::HdrExtendedSrgb => wgpu::TextureFormat::Rgba16Float,
            }
        }

        fn wgpu_color_space(self) -> wgpu::SurfaceColorSpace {
            match self {
                Self::SdrManaged | Self::SdrDeviceRgb => wgpu::SurfaceColorSpace::Srgb,
                Self::HdrExtendedSrgb => wgpu::SurfaceColorSpace::ExtendedSrgb,
            }
        }

        fn wants_edr(self) -> bool {
            matches!(self, Self::HdrExtendedSrgb)
        }

        fn expected_cg_colorspace(self) -> Option<CFRetained<CGColorSpace>> {
            let name = match self {
                Self::SdrManaged => unsafe { kCGColorSpaceSRGB },
                Self::SdrDeviceRgb => return None,
                Self::HdrExtendedSrgb => unsafe { kCGColorSpaceExtendedSRGB },
            };
            CGColorSpace::with_name(Some(name))
        }
    }

    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct BlitParams {
        rect: [f32; 4],
        matte: f32,
        clip_to_rect: u32,
        _pad0: u32,
        _pad1: u32,
    }

    struct ImportedTexture {
        weak_id: WeakTextureId,
        _texture: wgpu::Texture,
        view: wgpu::TextureView,
    }

    struct AttachedLayer {
        layer: Retained<CAMetalLayer>,
        surface: wgpu::Surface<'static>,
        configured: Option<(u32, u32, ColorMode)>,
    }

    struct GpuState {
        instance: wgpu::Instance,
        device: wgpu::Device,
        queue: wgpu::Queue,
        is_split: bool,
        bind_group_layout: wgpu::BindGroupLayout,
        sampler: wgpu::Sampler,
        uniform_buffer: wgpu::Buffer,
        region_uniform_buffer: wgpu::Buffer,
        sdr_pipeline: wgpu::RenderPipeline,
        hdr_pipeline: wgpu::RenderPipeline,
        snapshot_pipeline: wgpu::RenderPipeline,
        attached: Option<AttachedLayer>,
        imported: HashMap<u64, ImportedTexture>,
        cpu_upload_rev: u64,
        cpu_upload_tex: Option<(wgpu::Texture, wgpu::TextureView, [u32; 2])>,
        region_upload_rev: u64,
        region_upload_tex: Option<(wgpu::Texture, wgpu::TextureView, [u32; 2])>,
    }

    fn metal_device_registry_id(device: &wgpu::Device) -> Option<u64> {
        // SAFETY: `as_hal::<wgpu_hal::api::Metal>` yields the underlying Metal
        // device when running on the Metal backend.
        unsafe {
            device
                .as_hal::<wgpu_hal::api::Metal>()
                .map(|d| d.raw_device().registryID())
        }
    }

    pub(crate) struct ViewportPresenter {
        gpu: Option<GpuState>,
    }

    impl ViewportPresenter {
        /// Initializes Metal graphics devices and selects `RenderBackend` for
        /// `AppCore::bootstrap`. Uses dedicated split Metal devices when both
        /// adapters resolve to the same `MTLDevice::registryID()`, falling back
        /// cleanly to shared GPU or CPU on headless/unsupported hosts.
        pub(crate) fn create_with_backend(isolated_test: bool) -> (Self, RenderBackend) {
            match Self::try_init_metal(isolated_test) {
                Ok((gpu, backend)) => (Self { gpu: Some(gpu) }, backend),
                Err(_) => (Self { gpu: None }, RenderBackend::Cpu),
            }
        }

        fn try_init_metal(isolated_test: bool) -> Result<(GpuState, RenderBackend)> {
            let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
                backends: wgpu::Backends::METAL,
                flags: wgpu::InstanceFlags::from_build_config(),
                ..wgpu::InstanceDescriptor::new_without_display_handle()
            });

            let present_adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
                .context("request Metal present adapter")?;

            let present_limits = rawmakase_engine::develop::gpu::required_limits(&present_adapter);
            let (present_device, present_queue) =
                pollster::block_on(present_adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("RAWmakase macOS Metal presenter"),
                    required_limits: present_limits,
                    ..Default::default()
                }))
                .context("request Metal present device")?;

            let present_reg_id = metal_device_registry_id(&present_device);
            let present_info = present_adapter.get_info();

            // Attempt split dedicated compute device on the same physical GPU.
            let _ = isolated_test;
            let (is_split, backend) = match Self::try_open_compute_device(&instance, present_reg_id)
            {
                Some(shared) => (true, RenderBackend::GpuDedicatedDevice(Box::new(shared))),
                None => (
                    false,
                    RenderBackend::GpuShared(Box::new(SharedGpuDevice {
                        device: present_device.clone(),
                        queue: present_queue.clone(),
                        adapter: present_info,
                    })),
                ),
            };

            let shader = present_device.create_shader_module(wgpu::ShaderModuleDescriptor {
                label: Some("RAWmakase viewport blit shader"),
                source: wgpu::ShaderSource::Wgsl(include_str!("blit.wgsl").into()),
            });

            let bind_group_layout =
                present_device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
                    label: Some("RAWmakase viewport blit layout"),
                    entries: &[
                        wgpu::BindGroupLayoutEntry {
                            binding: 0,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Texture {
                                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                                view_dimension: wgpu::TextureViewDimension::D2,
                                multisampled: false,
                            },
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 1,
                            visibility: wgpu::ShaderStages::FRAGMENT,
                            ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                            count: None,
                        },
                        wgpu::BindGroupLayoutEntry {
                            binding: 2,
                            visibility: wgpu::ShaderStages::VERTEX_FRAGMENT,
                            ty: wgpu::BindingType::Buffer {
                                ty: wgpu::BufferBindingType::Uniform,
                                has_dynamic_offset: false,
                                min_binding_size: None,
                            },
                            count: None,
                        },
                    ],
                });

            let pipeline_layout =
                present_device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some("RAWmakase viewport blit pipeline layout"),
                    bind_group_layouts: &[Some(&bind_group_layout)],
                    immediate_size: 0,
                });

            let make_pipeline = |format: wgpu::TextureFormat, label: &'static str| {
                present_device.create_render_pipeline(&wgpu::RenderPipelineDescriptor {
                    label: Some(label),
                    layout: Some(&pipeline_layout),
                    vertex: wgpu::VertexState {
                        module: &shader,
                        entry_point: Some("vs_main"),
                        buffers: &[],
                        compilation_options: Default::default(),
                    },
                    fragment: Some(wgpu::FragmentState {
                        module: &shader,
                        entry_point: Some("fs_main"),
                        compilation_options: Default::default(),
                        targets: &[Some(wgpu::ColorTargetState {
                            format,
                            blend: None,
                            write_mask: wgpu::ColorWrites::ALL,
                        })],
                    }),
                    primitive: wgpu::PrimitiveState::default(),
                    depth_stencil: None,
                    multisample: wgpu::MultisampleState::default(),
                    multiview_mask: None,
                    cache: None,
                })
            };

            let sdr_pipeline = make_pipeline(wgpu::TextureFormat::Bgra8Unorm, "Viewport blit SDR");
            let hdr_pipeline = make_pipeline(wgpu::TextureFormat::Rgba16Float, "Viewport blit HDR");
            let snapshot_pipeline =
                make_pipeline(wgpu::TextureFormat::Rgba8Unorm, "Viewport blit Snapshot");

            let sampler = present_device.create_sampler(&wgpu::SamplerDescriptor {
                label: Some("RAWmakase viewport linear sampler"),
                mag_filter: wgpu::FilterMode::Linear,
                min_filter: wgpu::FilterMode::Linear,
                mipmap_filter: wgpu::MipmapFilterMode::Nearest,
                ..Default::default()
            });

            let uniform_buffer = present_device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("RAWmakase viewport blit params"),
                size: std::mem::size_of::<BlitParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });
            let region_uniform_buffer = present_device.create_buffer(&wgpu::BufferDescriptor {
                label: Some("RAWmakase viewport region blit params"),
                size: std::mem::size_of::<BlitParams>() as u64,
                usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                mapped_at_creation: false,
            });

            Ok((
                GpuState {
                    instance,
                    device: present_device,
                    queue: present_queue,
                    is_split,
                    bind_group_layout,
                    sampler,
                    uniform_buffer,
                    region_uniform_buffer,
                    sdr_pipeline,
                    hdr_pipeline,
                    snapshot_pipeline,
                    attached: None,
                    imported: HashMap::new(),
                    cpu_upload_rev: 0,
                    cpu_upload_tex: None,
                    region_upload_rev: 0,
                    region_upload_tex: None,
                },
                backend,
            ))
        }

        fn try_open_compute_device(
            instance: &wgpu::Instance,
            present_reg_id: Option<u64>,
        ) -> Option<SharedGpuDevice> {
            let present_id = present_reg_id?;
            let compute_adapter =
                pollster::block_on(instance.request_adapter(&wgpu::RequestAdapterOptions {
                    power_preference: wgpu::PowerPreference::HighPerformance,
                    force_fallback_adapter: false,
                    compatible_surface: None,
                    ..Default::default()
                }))
                .ok()?;
            let compute_info = compute_adapter.get_info();
            let compute_limits = rawmakase_engine::develop::gpu::required_limits(&compute_adapter);
            let (compute_device, compute_queue) =
                pollster::block_on(compute_adapter.request_device(&wgpu::DeviceDescriptor {
                    label: Some("RAWmakase macOS Metal compute"),
                    required_limits: compute_limits,
                    ..Default::default()
                }))
                .ok()?;
            let compute_id = metal_device_registry_id(&compute_device)?;
            if compute_id != present_id {
                return None;
            }
            Some(SharedGpuDevice {
                device: compute_device,
                queue: compute_queue,
                adapter: compute_info,
            })
        }

        /// Attaches a `CAMetalLayer` pointer from AppKit (`DevelopViewportNSView`).
        ///
        /// # Safety
        /// `ca_metal_layer` must be a valid Objective-C `CAMetalLayer` pointer
        /// on the AppKit main thread.
        pub(crate) unsafe fn attach_layer(&mut self, ca_metal_layer: *mut c_void) -> Result<()> {
            if self.gpu.is_none() {
                return Ok(());
            }
            self.detach_layer();
            let Some(gpu) = &mut self.gpu else {
                return Ok(());
            };
            // SAFETY: caller supplies a live `CAMetalLayer` pointer; retain it
            // for the lifetime of `wgpu::Surface<'static>`.
            let layer: Retained<CAMetalLayer> = unsafe {
                Retained::retain(ca_metal_layer as *mut CAMetalLayer)
                    .context("null or invalid CAMetalLayer")?
            };
            let surface = unsafe {
                gpu.instance
                    .create_surface_unsafe(wgpu::SurfaceTargetUnsafe::CoreAnimationLayer(
                        Retained::as_ptr(&layer) as *mut c_void,
                    ))
            }
            .context("create wgpu Surface from CAMetalLayer")?;
            gpu.attached = Some(AttachedLayer {
                layer,
                surface,
                configured: None,
            });
            Ok(())
        }

        /// Detaches the `CAMetalLayer` and drains in-flight blit submissions
        /// with a bounded poll so pinned `TextureLease`s return cleanly.
        pub(crate) fn detach_layer(&mut self) {
            let Some(gpu) = &mut self.gpu else {
                return;
            };
            gpu.attached = None;
            gpu.imported.clear();
            gpu.cpu_upload_tex = None;
            gpu.region_upload_tex = None;
            let _ = gpu.device.poll(wgpu::PollType::Wait {
                submission_index: None,
                timeout: Some(Duration::from_millis(250)),
            });
        }

        pub(crate) fn poll_completed(&mut self) {
            if let Some(gpu) = &mut self.gpu {
                let _ = gpu.device.poll(wgpu::PollType::Poll);
                gpu.imported.retain(|_, entry| entry.weak_id.is_alive());
            }
        }

        pub(crate) fn configure_and_present(
            &mut self,
            cfg: &RmViewportConfig,
            preview: &PreviewCoordinator,
            hdr_enabled: bool,
        ) -> Result<()> {
            let Some(gpu) = &mut self.gpu else {
                return Ok(());
            };
            let Some(attached) = &mut gpu.attached else {
                return Ok(());
            };

            let width = cfg.width_px.max(1);
            let height = cfg.height_px.max(1);
            let surface_is_hdr = matches!(
                preview.whole_surface.as_ref(),
                Some(PreviewSurface::GpuLease { hdr: Some(_), .. })
            );
            let color_mode = if hdr_enabled
                && !preview.sdr_preview
                && preview.monitor_profile.is_none()
                && cfg.hdr_potential > 1.05
                && surface_is_hdr
            {
                ColorMode::HdrExtendedSrgb
            } else if preview.monitor_profile.is_some() {
                ColorMode::SdrDeviceRgb
            } else {
                ColorMode::SdrManaged
            };

            attached
                .layer
                .setPresentsWithTransaction(cfg.in_live_resize);

            let configure_attached =
                |attached: &mut AttachedLayer, device: &wgpu::Device, is_split: bool| {
                    let surface_cfg = wgpu::SurfaceConfiguration {
                        usage: wgpu::TextureUsages::RENDER_ATTACHMENT,
                        format: color_mode.format(),
                        width,
                        height,
                        present_mode: wgpu::PresentMode::Fifo,
                        desired_maximum_frame_latency: 2,
                        alpha_mode: wgpu::CompositeAlphaMode::Opaque,
                        view_formats: vec![],
                        color_space: color_mode.wgpu_color_space(),
                    };
                    let _surface_guard =
                        (!is_split).then(rawmakase_engine::develop::gpu::reconfiguring_surface);
                    attached.surface.configure(device, &surface_cfg);

                    let expected_cs = color_mode.expected_cg_colorspace();
                    let expected_edr = color_mode.wants_edr();
                    if attached.layer.colorspace().as_deref() != expected_cs.as_deref() {
                        attached.layer.setColorspace(expected_cs.as_deref());
                    }
                    if attached.layer.wantsExtendedDynamicRangeContent() != expected_edr {
                        attached
                            .layer
                            .setWantsExtendedDynamicRangeContent(expected_edr);
                    }
                    attached.configured = Some((width, height, color_mode));
                };

            let device = &gpu.device;
            let is_split = gpu.is_split;
            if attached.configured != Some((width, height, color_mode)) {
                configure_attached(attached, device, is_split);
            }

            let Some(frame) = acquire_surface_frame_with_retry(
                attached,
                |attached| match attached.surface.get_current_texture() {
                    wgpu::CurrentSurfaceTexture::Success(f)
                    | wgpu::CurrentSurfaceTexture::Suboptimal(f) => SurfaceAcquire::Ready(f),
                    wgpu::CurrentSurfaceTexture::Outdated | wgpu::CurrentSurfaceTexture::Lost => {
                        SurfaceAcquire::Reconfigure
                    }
                    wgpu::CurrentSurfaceTexture::Timeout
                    | wgpu::CurrentSurfaceTexture::Occluded => SurfaceAcquire::Skip,
                    wgpu::CurrentSurfaceTexture::Validation => SurfaceAcquire::ValidationError,
                },
                |attached| {
                    attached.configured = None;
                    configure_attached(attached, device, is_split);
                },
                |attached| {
                    attached.configured = None;
                },
            )?
            else {
                return Ok(());
            };
            let target_view = frame
                .texture
                .create_view(&wgpu::TextureViewDescriptor::default());

            let prefer_hdr = color_mode == ColorMode::HdrExtendedSrgb;
            let source = resolve_source_view(gpu, preview, prefer_hdr)?;
            let region_source = if preview.zoom.on && preview.zoom.level >= 1.0 {
                resolve_region_view(gpu, preview, prefer_hdr)?
            } else {
                None
            };
            let mut encoder = gpu
                .device
                .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                    label: Some("RAWmakase viewport present"),
                });
            let mut pinned_leases: Vec<TextureLease> = Vec::with_capacity(2);
            if let Some((src_view, img_w, img_h, lease)) = source {
                let (base_params, photo_ndc) =
                    compute_photo_blit_params(width, height, img_w, img_h, preview);
                gpu.queue
                    .write_buffer(&gpu.uniform_buffer, 0, bytemuck::bytes_of(&base_params));
                let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("RAWmakase viewport blit bind group"),
                    layout: &gpu.bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&src_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: gpu.uniform_buffer.as_entire_binding(),
                        },
                    ],
                });
                let region_bind = if let Some((reg_view, reg_rect, reg_lease)) = region_source {
                    let reg_params =
                        compute_region_blit_params(photo_ndc, reg_rect, preview.frame_size);
                    gpu.queue.write_buffer(
                        &gpu.region_uniform_buffer,
                        0,
                        bytemuck::bytes_of(&reg_params),
                    );
                    let bg = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("RAWmakase viewport region bind group"),
                        layout: &gpu.bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&reg_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: gpu.region_uniform_buffer.as_entire_binding(),
                            },
                        ],
                    });
                    if let Some(rl) = reg_lease {
                        pinned_leases.push(rl);
                    }
                    Some(bg)
                } else {
                    None
                };
                if let Some(l) = lease {
                    pinned_leases.push(l);
                }
                let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("RAWmakase viewport blit pass"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: MATTE_SRGB as f64,
                                g: MATTE_SRGB as f64,
                                b: MATTE_SRGB as f64,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
                let pipeline = match color_mode.format() {
                    wgpu::TextureFormat::Rgba16Float => &gpu.hdr_pipeline,
                    _ => &gpu.sdr_pipeline,
                };
                pass.set_pipeline(pipeline);
                pass.set_bind_group(0, &bind_group, &[]);
                pass.draw(0..3, 0..1);
                if let Some(reg_bg) = &region_bind {
                    pass.set_bind_group(0, reg_bg, &[]);
                    pass.draw(0..3, 0..1);
                }
            } else {
                let _pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                    label: Some("RAWmakase viewport matte clear"),
                    color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                        view: &target_view,
                        depth_slice: None,
                        resolve_target: None,
                        ops: wgpu::Operations {
                            load: wgpu::LoadOp::Clear(wgpu::Color {
                                r: MATTE_SRGB as f64,
                                g: MATTE_SRGB as f64,
                                b: MATTE_SRGB as f64,
                                a: 1.0,
                            }),
                            store: wgpu::StoreOp::Store,
                        },
                    })],
                    depth_stencil_attachment: None,
                    timestamp_writes: None,
                    occlusion_query_set: None,
                    multiview_mask: None,
                });
            };

            gpu.queue.submit([encoder.finish()]);
            if !pinned_leases.is_empty() {
                gpu.queue.on_submitted_work_done(move || {
                    drop(pinned_leases);
                });
            }
            gpu.queue.present(frame);
            Ok(())
        }

        /// Renders the active Develop preview into an offscreen `Rgba8Unorm`
        /// texture and reads back RGBA8 pixels for deterministic visual tests
        /// (`ScreenshotTests.swift`).
        pub(crate) fn snapshot_rgba8(
            &mut self,
            width: u32,
            height: u32,
            preview: &PreviewCoordinator,
        ) -> Result<Arc<OwnedPixels>> {
            let width = width.max(1);
            let height = height.max(1);
            if let Some(gpu) = &mut self.gpu
                && let Ok(Some((src_view, img_w, img_h, lease))) =
                    resolve_source_view(gpu, preview, false)
            {
                let target = gpu.device.create_texture(&wgpu::TextureDescriptor {
                    label: Some("RAWmakase snapshot target"),
                    size: wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                    mip_level_count: 1,
                    sample_count: 1,
                    dimension: wgpu::TextureDimension::D2,
                    format: wgpu::TextureFormat::Rgba8Unorm,
                    usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
                    view_formats: &[],
                });
                let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
                let (params, photo_ndc) =
                    compute_photo_blit_params(width, height, img_w, img_h, preview);
                gpu.queue
                    .write_buffer(&gpu.uniform_buffer, 0, bytemuck::bytes_of(&params));
                let bind_group = gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                    label: Some("RAWmakase snapshot bind group"),
                    layout: &gpu.bind_group_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(&src_view),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                        },
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: gpu.uniform_buffer.as_entire_binding(),
                        },
                    ],
                });
                let region_source = if preview.zoom.on && preview.zoom.level >= 1.0 {
                    resolve_region_view(gpu, preview, false).ok().flatten()
                } else {
                    None
                };
                let mut pinned: Vec<TextureLease> = Vec::with_capacity(2);
                if let Some(l) = lease {
                    pinned.push(l);
                }
                let region_bg = if let Some((reg_view, reg_rect, reg_lease)) = region_source {
                    let reg_params =
                        compute_region_blit_params(photo_ndc, reg_rect, preview.frame_size);
                    gpu.queue.write_buffer(
                        &gpu.region_uniform_buffer,
                        0,
                        bytemuck::bytes_of(&reg_params),
                    );
                    if let Some(rl) = reg_lease {
                        pinned.push(rl);
                    }
                    Some(gpu.device.create_bind_group(&wgpu::BindGroupDescriptor {
                        label: Some("RAWmakase snapshot region bind group"),
                        layout: &gpu.bind_group_layout,
                        entries: &[
                            wgpu::BindGroupEntry {
                                binding: 0,
                                resource: wgpu::BindingResource::TextureView(&reg_view),
                            },
                            wgpu::BindGroupEntry {
                                binding: 1,
                                resource: wgpu::BindingResource::Sampler(&gpu.sampler),
                            },
                            wgpu::BindGroupEntry {
                                binding: 2,
                                resource: gpu.region_uniform_buffer.as_entire_binding(),
                            },
                        ],
                    }))
                } else {
                    None
                };
                let bytes_per_row =
                    (width * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
                let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
                    label: Some("RAWmakase snapshot staging"),
                    size: bytes_per_row as u64 * height as u64,
                    usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
                    mapped_at_creation: false,
                });
                let mut encoder =
                    gpu.device
                        .create_command_encoder(&wgpu::CommandEncoderDescriptor {
                            label: Some("RAWmakase snapshot encoder"),
                        });
                {
                    let mut pass = encoder.begin_render_pass(&wgpu::RenderPassDescriptor {
                        label: Some("RAWmakase snapshot pass"),
                        color_attachments: &[Some(wgpu::RenderPassColorAttachment {
                            view: &target_view,
                            depth_slice: None,
                            resolve_target: None,
                            ops: wgpu::Operations {
                                load: wgpu::LoadOp::Clear(wgpu::Color {
                                    r: MATTE_SRGB as f64,
                                    g: MATTE_SRGB as f64,
                                    b: MATTE_SRGB as f64,
                                    a: 1.0,
                                }),
                                store: wgpu::StoreOp::Store,
                            },
                        })],
                        depth_stencil_attachment: None,
                        timestamp_writes: None,
                        occlusion_query_set: None,
                        multiview_mask: None,
                    });
                    pass.set_pipeline(&gpu.snapshot_pipeline);
                    pass.set_bind_group(0, &bind_group, &[]);
                    pass.draw(0..3, 0..1);
                    if let Some(rbg) = &region_bg {
                        pass.set_bind_group(0, rbg, &[]);
                        pass.draw(0..3, 0..1);
                    }
                }
                encoder.copy_texture_to_buffer(
                    target.as_image_copy(),
                    wgpu::TexelCopyBufferInfo {
                        buffer: &staging,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(bytes_per_row),
                            rows_per_image: None,
                        },
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                let _sub = gpu.queue.submit([encoder.finish()]);
                if !pinned.is_empty() {
                    gpu.queue.on_submitted_work_done(move || drop(pinned));
                }
                let (tx, rx) = std::sync::mpsc::channel();
                staging.slice(..).map_async(wgpu::MapMode::Read, move |r| {
                    let _ = tx.send(r);
                });
                let _ = gpu.device.poll(wgpu::PollType::Wait {
                    submission_index: None,
                    timeout: Some(Duration::from_secs(5)),
                });
                rx.recv_timeout(Duration::from_secs(5))??;
                let mapped = staging.slice(..).get_mapped_range()?;
                let mut out = Vec::with_capacity(width as usize * height as usize * 4);
                let row_len = width as usize * 4;
                for row in mapped
                    .chunks_exact(bytes_per_row as usize)
                    .take(height as usize)
                {
                    out.extend_from_slice(&row[..row_len]);
                }
                drop(mapped);
                staging.unmap();
                return Ok(OwnedPixels::from_rgba8(
                    width,
                    height,
                    out,
                    preview.surface_revision,
                ));
            }
            Ok(cpu_fallback_snapshot(width, height, preview))
        }
    }

    fn compute_photo_blit_params(
        vp_w: u32,
        vp_h: u32,
        img_w: u32,
        img_h: u32,
        preview: &PreviewCoordinator,
    ) -> (BlitParams, [f32; 4]) {
        let vw = vp_w.max(1) as f32;
        let vh = vp_h.max(1) as f32;
        let frame_w = if preview.frame_size[0] > 1 {
            preview.frame_size[0] as f32
        } else {
            img_w.max(1) as f32
        };
        let frame_h = if preview.frame_size[1] > 1 {
            preview.frame_size[1] as f32
        } else {
            img_h.max(1) as f32
        };
        let area = rawmakase_app::app::image_buffer::Rect2::from_min_size([0.0, 0.0], [vw, vh]);
        let rect = preview.zoom.photo_rect(area, [frame_w, frame_h], 1.0);
        // Convert screen pixel coordinates (top-left origin) to NDC (-1..+1, +Y up).
        let min_x = (rect.min[0] / vw) * 2.0 - 1.0;
        let max_x = (rect.max[0] / vw) * 2.0 - 1.0;
        let max_y = 1.0 - (rect.min[1] / vh) * 2.0;
        let min_y = 1.0 - (rect.max[1] / vh) * 2.0;
        let ndc = [min_x, min_y, max_x, max_y];
        (
            BlitParams {
                rect: ndc,
                matte: MATTE_SRGB,
                clip_to_rect: 0,
                _pad0: 0,
                _pad1: 0,
            },
            ndc,
        )
    }

    fn compute_region_blit_params(
        photo_ndc: [f32; 4],
        region_rect: [u32; 4],
        frame_size: [u32; 2],
    ) -> BlitParams {
        let fw = frame_size[0].max(1) as f32;
        let fh = frame_size[1].max(1) as f32;
        let u0 = (region_rect[0] as f32 / fw).clamp(0.0, 1.0);
        let v0 = (region_rect[1] as f32 / fh).clamp(0.0, 1.0);
        let u1 = ((region_rect[0] + region_rect[2]) as f32 / fw).clamp(0.0, 1.0);
        let v1 = ((region_rect[1] + region_rect[3]) as f32 / fh).clamp(0.0, 1.0);
        let pw = photo_ndc[2] - photo_ndc[0];
        let ph = photo_ndc[3] - photo_ndc[1];
        let min_x = photo_ndc[0] + u0 * pw;
        let max_x = photo_ndc[0] + u1 * pw;
        let max_y = photo_ndc[3] - v0 * ph;
        let min_y = photo_ndc[3] - v1 * ph;
        BlitParams {
            rect: [min_x, min_y, max_x, max_y],
            matte: MATTE_SRGB,
            clip_to_rect: 1,
            _pad0: 0,
            _pad1: 0,
        }
    }

    type ResolvedSource = (wgpu::TextureView, u32, u32, Option<TextureLease>);
    type ResolvedRegion = (wgpu::TextureView, [u32; 4], Option<TextureLease>);

    fn resolve_region_view(
        gpu: &mut GpuState,
        preview: &PreviewCoordinator,
        prefer_hdr: bool,
    ) -> Result<Option<ResolvedRegion>> {
        let (Some(surface), Some(rect)) = (&preview.region_surface, preview.region_rect) else {
            return Ok(None);
        };
        match surface {
            PreviewSurface::GpuLease { sdr, hdr, .. } => {
                let lease = if prefer_hdr && let Some(hdr) = hdr {
                    &hdr.texture
                } else {
                    sdr
                };
                let view = resolve_lease_view(gpu, lease)?;
                Ok(Some((view, rect, Some(lease.clone()))))
            }
            PreviewSurface::CpuRgb8 {
                image, display_rgb, ..
            } => {
                let view = upload_region_rgb(
                    gpu,
                    preview.surface_revision,
                    image.width,
                    image.height,
                    display_rgb,
                );
                Ok(Some((view, rect, None)))
            }
            PreviewSurface::ReadbackRgba8 {
                width,
                height,
                rgba,
            } => {
                let view = upload_region_rgba(gpu, preview.surface_revision, *width, *height, rgba);
                Ok(Some((view, rect, None)))
            }
        }
    }

    fn upload_region_rgb(
        gpu: &mut GpuState,
        rev: u64,
        w: u32,
        h: u32,
        rgb: &[u8],
    ) -> wgpu::TextureView {
        if gpu.region_upload_rev == rev
            && let Some((_, view, size)) = &gpu.region_upload_tex
            && *size == [w, h]
        {
            return view.clone();
        }
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for px in rgb.as_chunks::<3>().0.iter().take(w as usize * h as usize) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        upload_region_rgba(gpu, rev, w, h, &rgba)
    }

    fn upload_region_rgba(
        gpu: &mut GpuState,
        rev: u64,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> wgpu::TextureView {
        if gpu.region_upload_rev == rev
            && let Some((_, view, size)) = &gpu.region_upload_tex
            && *size == [w, h]
        {
            return view.clone();
        }
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("RAWmakase CPU region upload"),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        gpu.region_upload_rev = rev;
        gpu.region_upload_tex = Some((tex, view.clone(), [w, h]));
        view
    }

    fn resolve_source_view(
        gpu: &mut GpuState,
        preview: &PreviewCoordinator,
        prefer_hdr: bool,
    ) -> Result<Option<ResolvedSource>> {
        if let Some(surface) = &preview.whole_surface {
            match surface {
                PreviewSurface::GpuLease { sdr, hdr, .. } => {
                    let lease = if prefer_hdr && let Some(hdr) = hdr {
                        &hdr.texture
                    } else {
                        sdr
                    };
                    let [w, h] = lease.size();
                    let view = resolve_lease_view(gpu, lease)?;
                    return Ok(Some((view, w, h, Some(lease.clone()))));
                }
                PreviewSurface::CpuRgb8 {
                    image, display_rgb, ..
                } => {
                    let view = upload_cpu_rgb(
                        gpu,
                        preview.surface_revision,
                        image.width,
                        image.height,
                        display_rgb,
                    );
                    return Ok(Some((view, image.width, image.height, None)));
                }
                PreviewSurface::ReadbackRgba8 {
                    width,
                    height,
                    rgba,
                } => {
                    let view =
                        upload_cpu_rgba(gpu, preview.surface_revision, *width, *height, rgba);
                    return Ok(Some((view, *width, *height, None)));
                }
            }
        }
        if let Some(img) = &preview.embedded {
            let view = upload_cpu_rgb(
                gpu,
                preview.surface_revision,
                img.width(),
                img.height(),
                img.as_raw(),
            );
            return Ok(Some((view, img.width(), img.height(), None)));
        }
        Ok(None)
    }

    fn resolve_lease_view(gpu: &mut GpuState, lease: &TextureLease) -> Result<wgpu::TextureView> {
        if !gpu.is_split {
            return Ok(lease
                .texture()
                .create_view(&wgpu::TextureViewDescriptor::default()));
        }
        gpu.imported.retain(|_, entry| entry.weak_id.is_alive());
        let id = lease.id();
        if let Some(cached) = gpu.imported.get(&id) {
            return Ok(cached.view.clone());
        }
        let [width, height] = lease.size();
        let format = lease.format();
        // SAFETY: Both compute and present devices share the same physical
        // `MTLDevice::registryID()`, so zero-copy `MTLTexture` import is sound
        // while `TextureLease` keeps the backing allocation alive.
        let mtl_tex: Retained<ProtocolObject<dyn objc2_metal::MTLTexture>> = unsafe {
            let hal_tex = lease
                .texture()
                .as_hal::<wgpu_hal::api::Metal>()
                .context("compute preview texture is not Metal")?;
            hal_tex.raw_handle().retain()
        };
        let hal_imported = unsafe {
            wgpu_hal::metal::Device::texture_from_raw(
                mtl_tex,
                format,
                MTLTextureType::Type2D,
                1,
                1,
                wgpu_hal::CopyExtent {
                    width,
                    height,
                    depth: 1,
                },
                None,
            )
        };
        let desc = wgpu::TextureDescriptor {
            label: Some("RAWmakase imported preview MTLTexture"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        };
        let imported_tex = unsafe {
            gpu.device.create_texture_from_hal::<wgpu_hal::api::Metal>(
                hal_imported,
                &desc,
                wgpu::wgt::TextureUses::RESOURCE,
            )
        };
        let view = imported_tex.create_view(&wgpu::TextureViewDescriptor::default());
        gpu.imported.insert(
            id,
            ImportedTexture {
                weak_id: lease.weak_id(),
                _texture: imported_tex,
                view: view.clone(),
            },
        );
        Ok(view)
    }

    fn upload_cpu_rgb(
        gpu: &mut GpuState,
        rev: u64,
        w: u32,
        h: u32,
        rgb: &[u8],
    ) -> wgpu::TextureView {
        if gpu.cpu_upload_rev == rev
            && let Some((_, view, size)) = &gpu.cpu_upload_tex
            && *size == [w, h]
        {
            return view.clone();
        }
        let mut rgba = Vec::with_capacity(w as usize * h as usize * 4);
        for px in rgb.as_chunks::<3>().0.iter().take(w as usize * h as usize) {
            rgba.extend_from_slice(&[px[0], px[1], px[2], 255]);
        }
        upload_cpu_rgba(gpu, rev, w, h, &rgba)
    }

    fn upload_cpu_rgba(
        gpu: &mut GpuState,
        rev: u64,
        w: u32,
        h: u32,
        rgba: &[u8],
    ) -> wgpu::TextureView {
        if gpu.cpu_upload_rev == rev
            && let Some((_, view, size)) = &gpu.cpu_upload_tex
            && *size == [w, h]
        {
            return view.clone();
        }
        let tex = gpu.device.create_texture(&wgpu::TextureDescriptor {
            label: Some("RAWmakase CPU preview upload"),
            size: wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::Rgba8Unorm,
            usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
            view_formats: &[],
        });
        gpu.queue.write_texture(
            tex.as_image_copy(),
            rgba,
            wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(w * 4),
                rows_per_image: Some(h),
            },
            wgpu::Extent3d {
                width: w.max(1),
                height: h.max(1),
                depth_or_array_layers: 1,
            },
        );
        let view = tex.create_view(&wgpu::TextureViewDescriptor::default());
        gpu.cpu_upload_rev = rev;
        gpu.cpu_upload_tex = Some((tex, view.clone(), [w, h]));
        view
    }
}

#[cfg(not(target_os = "macos"))]
mod stub_impl {
    use super::*;
    use anyhow::Result;

    pub(crate) struct ViewportPresenter;

    impl ViewportPresenter {
        pub(crate) fn create_with_backend(_isolated_test: bool) -> (Self, RenderBackend) {
            (Self, RenderBackend::Cpu)
        }

        pub(crate) unsafe fn attach_layer(&mut self, _ca_metal_layer: *mut c_void) -> Result<()> {
            Ok(())
        }

        pub(crate) fn detach_layer(&mut self) {}

        pub(crate) fn poll_completed(&mut self) {}

        pub(crate) fn configure_and_present(
            &mut self,
            _cfg: &RmViewportConfig,
            _preview: &PreviewCoordinator,
            _hdr_enabled: bool,
        ) -> Result<()> {
            Ok(())
        }

        pub(crate) fn snapshot_rgba8(
            &mut self,
            width: u32,
            height: u32,
            preview: &PreviewCoordinator,
        ) -> Result<Arc<OwnedPixels>> {
            Ok(cpu_fallback_snapshot(width, height, preview))
        }
    }
}

#[cfg(target_os = "macos")]
pub(crate) use macos_impl::ViewportPresenter;
#[cfg(not(target_os = "macos"))]
pub(crate) use stub_impl::ViewportPresenter;

/// CPU fallback snapshot renderer (dark matte `Tone::DEEP` + letterboxed preview).
pub(crate) fn cpu_fallback_snapshot(
    width: u32,
    height: u32,
    preview: &PreviewCoordinator,
) -> Arc<OwnedPixels> {
    let w = width.max(1) as usize;
    let h = height.max(1) as usize;
    let mut out = vec![15u8; w * h * 4];
    for px in out.as_chunks_mut::<4>().0 {
        px[3] = 255;
    }
    let src: Option<(u32, u32, Vec<u8>, usize)> = match preview.whole_surface.as_ref() {
        Some(PreviewSurface::CpuRgb8 {
            image, display_rgb, ..
        }) => Some((image.width, image.height, display_rgb.clone(), 3)),
        Some(PreviewSurface::ReadbackRgba8 {
            width,
            height,
            rgba,
        }) => Some((*width, *height, rgba.clone(), 4)),
        _ => preview
            .embedded
            .as_ref()
            .map(|img| (img.width(), img.height(), img.as_raw().clone(), 3)),
    };
    if let Some((sw, sh, bytes, stride)) = src
        && sw > 0
        && sh > 0
    {
        let scale = (w as f32 / sw as f32).min(h as f32 / sh as f32);
        let dst_w = ((sw as f32 * scale).round() as usize).clamp(1, w);
        let dst_h = ((sh as f32 * scale).round() as usize).clamp(1, h);
        let ox = (w - dst_w) / 2;
        let oy = (h - dst_h) / 2;
        for dy in 0..dst_h {
            let sy = ((dy * sh as usize) / dst_h).min(sh as usize - 1);
            for dx in 0..dst_w {
                let sx = ((dx * sw as usize) / dst_w).min(sw as usize - 1);
                let si = (sy * sw as usize + sx) * stride;
                let di = ((oy + dy) * w + (ox + dx)) * 4;
                if si + 3 <= bytes.len() {
                    out[di] = bytes[si];
                    out[di + 1] = bytes[si + 1];
                    out[di + 2] = bytes[si + 2];
                    out[di + 3] = 255;
                }
            }
        }
    }
    OwnedPixels::from_rgba8(width.max(1), height.max(1), out, preview.surface_revision)
}

#[cfg(any(target_os = "macos", test))]
pub(crate) enum SurfaceAcquire<T> {
    Ready(T),
    Reconfigure,
    Skip,
    ValidationError,
}

/// Acquires a Metal drawable frame, reconfiguring and retrying once on
/// `Outdated` / `Lost` so event-driven (0% idle CPU) presentation does not drop
/// the frame and leave the viewport blank.
#[cfg(any(target_os = "macos", test))]
pub(crate) fn acquire_surface_frame_with_retry<C, T>(
    ctx: &mut C,
    mut acquire: impl FnMut(&mut C) -> SurfaceAcquire<T>,
    mut reconfigure: impl FnMut(&mut C),
    mut invalidate: impl FnMut(&mut C),
) -> anyhow::Result<Option<T>> {
    match acquire(ctx) {
        SurfaceAcquire::Ready(frame) => Ok(Some(frame)),
        SurfaceAcquire::Skip => Ok(None),
        SurfaceAcquire::ValidationError => {
            Err(anyhow::anyhow!("Metal drawable validation failure"))
        }
        SurfaceAcquire::Reconfigure => {
            reconfigure(ctx);
            match acquire(ctx) {
                SurfaceAcquire::Ready(frame) => Ok(Some(frame)),
                SurfaceAcquire::Reconfigure => {
                    invalidate(ctx);
                    Ok(None)
                }
                SurfaceAcquire::Skip => Ok(None),
                SurfaceAcquire::ValidationError => {
                    Err(anyhow::anyhow!("Metal drawable validation failure"))
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn outdated_or_lost_surface_reconfigures_and_retries_once() {
        let mut state = (0usize, 0usize, 0usize);
        let frame = acquire_surface_frame_with_retry(
            &mut state,
            |s| {
                s.0 += 1;
                if s.0 == 1 {
                    SurfaceAcquire::Reconfigure
                } else {
                    SurfaceAcquire::Ready(42u32)
                }
            },
            |s| s.1 += 1,
            |s| s.2 += 1,
        )
        .unwrap();
        assert_eq!(frame, Some(42));
        assert_eq!(state, (2, 1, 0));
    }

    #[test]
    fn persistent_outdated_invalidates_after_single_retry() {
        let mut state = (0usize, 0usize, 0usize);
        let frame: Option<u32> = acquire_surface_frame_with_retry(
            &mut state,
            |s| {
                s.0 += 1;
                SurfaceAcquire::Reconfigure
            },
            |s| s.1 += 1,
            |s| s.2 += 1,
        )
        .unwrap();
        assert_eq!(frame, None);
        assert_eq!(state, (2, 1, 1));
    }

    #[test]
    fn validation_error_returns_err() {
        let mut state = ();
        let res: anyhow::Result<Option<u32>> = acquire_surface_frame_with_retry(
            &mut state,
            |_| SurfaceAcquire::ValidationError,
            |_| unreachable!(),
            |_| unreachable!(),
        );
        assert!(res.is_err());
    }

    #[test]
    fn skip_returns_none_without_reconfiguring() {
        let mut state = (0usize, 0usize, 0usize);
        let frame: Option<u32> = acquire_surface_frame_with_retry(
            &mut state,
            |s| {
                s.0 += 1;
                SurfaceAcquire::Skip
            },
            |s| s.1 += 1,
            |s| s.2 += 1,
        )
        .unwrap();
        assert_eq!(frame, None);
        assert_eq!(state, (1, 0, 0));

        let mut retry_state = (0usize, 0usize, 0usize);
        let retry_frame: Option<u32> = acquire_surface_frame_with_retry(
            &mut retry_state,
            |s| {
                s.0 += 1;
                if s.0 == 1 {
                    SurfaceAcquire::Reconfigure
                } else {
                    SurfaceAcquire::Skip
                }
            },
            |s| s.1 += 1,
            |s| s.2 += 1,
        )
        .unwrap();
        assert_eq!(retry_frame, None);
        assert_eq!(retry_state, (2, 1, 0));
    }
}
