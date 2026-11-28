//! The library's GPU: a context of its own device, the app's, and none. The
//! tests that render on the GPU need a hardware adapter of a backend compiled
//! in, and are ignored; run them with
//! `cargo test -p rawmakase-core --features gpu-vulkan -- --ignored gpu::`
//! (or `gpu-metal`, `gpu-dx12`).
use crate::*;
use std::path::{Path, PathBuf};

fn chart() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../tests/corpus/charts/synthetic-d65.dng")
}

/// A photo of the chart, decoded, and its starting recipe, in `ctx`.
fn opened(ctx: &Context) -> (Image, Recipe) {
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let defaults = ctx.raw_defaults(&RawDefaults::default());
    let mut recipe = photo.starting_recipe(&defaults).unwrap();
    photo.set(&mut recipe, Parameter::Exposure, 0.3).unwrap();
    (image, recipe)
}

/// The largest difference between two frames' 8-bit samples.
fn largest_difference(a: &[u8], b: &[u8]) -> u8 {
    assert_eq!(a.len(), b.len());
    a.iter()
        .zip(b)
        .map(|(a, b)| a.abs_diff(*b))
        .max()
        .unwrap_or(0)
}

fn on_gpu() -> Context {
    let ctx = Context::builder().build().unwrap();
    let adapter = ctx.gpu_adapter().expect("a hardware GPU adapter");
    eprintln!("GPU: {} ({:?})", adapter.name, adapter.backend);
    ctx
}

#[test]
fn a_context_with_its_gpu_off_renders_on_the_cpu_and_says_why() {
    let ctx = Context::builder().gpu(Gpu::Off).build().unwrap();
    let e = ctx.gpu_adapter().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
    let (image, recipe) = opened(&ctx);
    let frame = ctx
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(!frame.on_gpu());
    // No device of the app's to present on.
    let e = ctx
        .renderer()
        .present(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
}

#[test]
fn the_default_options_ask_for_every_backend_compiled() {
    let options = GpuOptions::default();
    assert_eq!(options.backends, GpuBackend::ALL);
    // DirectX 12 before Vulkan, as the desktop tries them (#623).
    #[cfg(all(feature = "gpu-dx12", feature = "gpu-vulkan"))]
    {
        let at = |b| GpuBackend::ALL.iter().position(|&x| x == b).unwrap();
        assert!(at(GpuBackend::Dx12) < at(GpuBackend::Vulkan));
    }
    assert!(!options.backends.is_empty());
    assert_eq!(
        options.power_preference,
        wgpu::PowerPreference::HighPerformance
    );
    assert!(options.dxc_dir.is_none());
    assert!(matches!(Gpu::default(), Gpu::Open(_)));
}

/// A context with no backend to look in finds no adapter, and its renderers
/// are the CPU's.
#[test]
fn a_context_with_no_backend_renders_on_the_cpu() {
    let ctx = Context::builder()
        .gpu(Gpu::Open(GpuOptions {
            backends: Vec::new(),
            ..GpuOptions::default()
        }))
        .build()
        .unwrap();
    let e = ctx.gpu_adapter().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
    let (image, recipe) = opened(&ctx);
    let frame = ctx
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(!frame.on_gpu());
}

/// Pixels from the GPU are finished there and read back as 8-bit, within a
/// few levels of the CPU's: the whole photo, a region and a region's draft.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn frames_rendered_on_the_gpu_match_the_cpus() {
    let gpu = on_gpu();
    let cpu = Context::builder().gpu(Gpu::Off).build().unwrap();
    let (image, mut recipe) = opened(&gpu);
    // Grain and a vignette, which the CPU finishes when the GPU's frame is
    // read back as floats.
    recipe.0.effects.grain = 0.4;
    recipe.0.effects.vignette = -0.3;
    let mut on_gpu = gpu.renderer();
    let mut on_cpu = cpu.renderer();
    for view in [
        View::Fit(400),
        View::Fit(0),
        View::Region([100, 50, 200, 120]),
    ] {
        let a = on_gpu.render(&image, &recipe, view, Cancel::NEVER).unwrap();
        let b = on_cpu.render(&image, &recipe, view, Cancel::NEVER).unwrap();
        assert!(a.on_gpu() && !b.on_gpu(), "{view:?}");
        assert_eq!((a.width(), a.height()), (b.width(), b.height()), "{view:?}");
        let rgba = a.rgba8();
        assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
        assert_eq!(a.rgb8().len(), b.rgb8().len());
        // Grain is drawn from the same field on both; the rest differs by
        // rounding and the finishing's order.
        let most = largest_difference(&a.rgb8(), &b.rgb8());
        assert!(most <= 8, "{view:?}: {most}");
        assert_eq!(
            a.rgb16(),
            a.rgb8()
                .iter()
                .map(|v| u16::from(*v) * 257)
                .collect::<Vec<_>>()
        );
    }
    let region = View::Region([0, 0, 600, 400]);
    let draft = on_gpu
        .render_draft(&image, &recipe, region, Cancel::NEVER)
        .unwrap();
    assert!(draft.is_draft() && draft.on_gpu());
    assert!(draft.width() <= 300 && draft.height() <= 200, "{draft:?}");
}

/// The app's own device: frames are textures on it, which the renderer never
/// writes into while the app holds their frame.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn frames_are_presented_on_the_apps_device_and_kept_while_held() {
    let (device, queue, adapter) = apps_device();
    let ctx = Context::builder()
        .gpu(Gpu::Device {
            device,
            queue,
            adapter,
        })
        .build()
        .unwrap();
    let (image, recipe) = opened(&ctx);
    let mut renderer = ctx.renderer();
    let view = View::Fit(400);
    let first = renderer
        .present(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    assert!(first.on_gpu() && !first.is_draft());
    assert_eq!(
        (first.width(), first.height()),
        image.size_in(&recipe, view).unwrap()
    );
    assert_eq!(first.texture().format(), wgpu::TextureFormat::Rgba8Unorm);
    let usage = first.texture().usage();
    assert!(usage.contains(wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_SRC));
    // Held frames keep their textures: each new frame is another.
    let second = renderer
        .present(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    let third = renderer
        .present(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    assert!(first.texture() != second.texture() && second.texture() != third.texture());
    assert!(first.texture() != third.texture());
    // Let go, a texture is used again.
    let kept = [first.texture().clone(), second.texture().clone()];
    drop((first, second, third));
    let next = renderer
        .present(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    let again = renderer
        .present(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    assert!(
        kept.iter()
            .any(|t| t == next.texture() || t == again.texture()),
        "a texture let go is used again"
    );
    // Pixels from the same renderer still come back.
    let frame = renderer
        .render(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    assert!(frame.on_gpu());
}

/// A texture's pixels, read back.
fn read(device: &wgpu::Device, queue: &wgpu::Queue, texture: &wgpu::Texture) -> Vec<u8> {
    let width = texture.width() * 4;
    let row = width.next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: u64::from(row) * u64::from(texture.height()),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = device.create_command_encoder(&Default::default());
    encoder.copy_texture_to_buffer(
        texture.as_image_copy(),
        wgpu::TexelCopyBufferInfo {
            buffer: &buffer,
            layout: wgpu::TexelCopyBufferLayout {
                offset: 0,
                bytes_per_row: Some(row),
                rows_per_image: None,
            },
        },
        texture.size(),
    );
    queue.submit([encoder.finish()]);
    buffer
        .slice(..)
        .map_async(wgpu::MapMode::Read, |r| r.unwrap());
    device
        .poll(wgpu::PollType::Wait {
            submission_index: None,
            timeout: None,
        })
        .unwrap();
    let bytes = buffer.slice(..).get_mapped_range().unwrap();
    bytes
        .chunks_exact(row as usize)
        .flat_map(|r| &r[..width as usize])
        .copied()
        .collect()
}

/// The app's own device, as `rawmakase_engine` opens one, with its queue.
fn apps_device() -> (wgpu::Device, wgpu::Queue, wgpu::AdapterInfo) {
    rawmakase_engine::develop::gpu::open(
        &rawmakase_engine::develop::gpu::Options::default(),
        "the app's",
    )
    .expect("a hardware GPU adapter")
}

/// Whatever else the renderer renders (pixels, a draft, another region of the
/// same size), a frame the app holds keeps its pixels.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_held_frame_is_never_written_into() {
    let (device, queue, adapter) = apps_device();
    let ctx = Context::builder()
        .gpu(Gpu::Device {
            device: device.clone(),
            queue: queue.clone(),
            adapter,
        })
        .build()
        .unwrap();
    let (image, dark) = opened(&ctx);
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let mut bright = dark.clone();
    photo.set(&mut bright, Parameter::Exposure, 2.5).unwrap();
    let mut renderer = ctx.renderer();
    for (held_view, then) in [
        (View::Fit(400), View::Fit(400)),
        (
            View::Region([0, 0, 200, 120]),
            View::Region([100, 50, 200, 120]),
        ),
    ] {
        let held = renderer
            .present(&image, &dark, held_view, Cancel::NEVER)
            .unwrap();
        let before = read(&device, &queue, held.texture());
        renderer
            .render(&image, &bright, then, Cancel::NEVER)
            .unwrap();
        renderer
            .render_draft(&image, &bright, then, Cancel::NEVER)
            .unwrap();
        let other = renderer
            .present(&image, &bright, then, Cancel::NEVER)
            .unwrap();
        assert!(other.texture() != held.texture(), "{held_view:?}");
        assert_eq!(
            read(&device, &queue, held.texture()),
            before,
            "{held_view:?}"
        );
    }
}

/// A frame larger than the app's device's textures is refused as
/// unsupported, not a panic, whether the GPU or the CPU rendered it.
/// A context on the app's own device, made with `limits` from what the
/// adapter allows.
fn on_a_device_with(limits: impl FnOnce(wgpu::Limits) -> wgpu::Limits) -> Context {
    let instance = wgpu::Instance::new(wgpu::InstanceDescriptor {
        backends: wgpu::Backends::PRIMARY,
        ..wgpu::InstanceDescriptor::new_without_display_handle()
    });
    let adapter =
        pollster::block_on(instance.request_adapter(&Default::default())).expect("a GPU adapter");
    let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
        required_limits: limits(Gpu::limits(&adapter)),
        ..Default::default()
    }))
    .unwrap();
    Context::builder()
        .gpu(Gpu::Device {
            device,
            queue,
            adapter: adapter.get_info(),
        })
        .build()
        .unwrap()
}

#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_frame_larger_than_the_apps_textures_is_refused() {
    let ctx = on_a_device_with(|limits| wgpu::Limits {
        max_texture_dimension_2d: 512,
        ..limits
    });
    let (image, recipe) = opened(&ctx);
    let mut renderer = ctx.renderer();
    let before = renderer
        .present(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap();
    assert!(before.on_gpu());
    let e = renderer
        .present(&image, &recipe, View::Fit(0), Cancel::NEVER)
        .unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
    // As pixels it is given, finished on the CPU. A frame that fits is still
    // given, and still from the GPU: one too large turned nothing off.
    let pixels = renderer
        .render(&image, &recipe, View::Fit(0), Cancel::NEVER)
        .unwrap();
    assert_eq!(pixels.width(), 970);
    let small = renderer
        .present(&image, &recipe, View::Fit(400), Cancel::NEVER)
        .unwrap();
    assert_eq!(small.width().max(small.height()), 400);
    assert!(small.on_gpu());
}

/// The app's device on an adapter renderers don't compute on is no GPU of the
/// context's: it says so, and frames render on the CPU.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_software_adapter_of_the_apps_is_no_gpu() {
    let (device, queue, mut adapter) = apps_device();
    adapter.device_type = wgpu::DeviceType::Cpu;
    let ctx = Context::builder()
        .gpu(Gpu::Device {
            device,
            queue,
            adapter,
        })
        .build()
        .unwrap();
    let e = ctx.gpu_adapter().unwrap_err();
    assert_eq!(e.kind(), ErrorKind::Unsupported, "{e:#}");
    let (image, recipe) = opened(&ctx);
    let frame = ctx
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(!frame.on_gpu());
}

/// A full frame whose buffers the device's can't hold is finished on the
/// CPU, and the next frame that fits is the GPU's again: one too large turns
/// nothing off.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_frame_larger_than_the_devices_buffers_keeps_the_gpu() {
    // The chart in full is 970 × 742: 8.6 MB of float RGB, past 6 MiB.
    let ctx = on_a_device_with(|limits| wgpu::Limits {
        max_storage_buffer_binding_size: 6 << 20,
        max_buffer_size: 6 << 20,
        ..limits
    });
    let (image, recipe) = opened(&ctx);
    let mut renderer = ctx.renderer();
    let small = View::Fit(256);
    let before = renderer
        .render(&image, &recipe, small, Cancel::NEVER)
        .unwrap();
    assert!(before.on_gpu());
    let full = renderer
        .render(&image, &recipe, View::Fit(0), Cancel::NEVER)
        .unwrap();
    assert_eq!((full.width(), full.height()), (970, 742));
    let after = renderer
        .render(&image, &recipe, small, Cancel::NEVER)
        .unwrap();
    assert!(
        after.on_gpu(),
        "the GPU was turned off by a frame too large for it"
    );
}

/// A one-off frame is the CPU's, whatever the context's GPU: a renderer on the
/// GPU would compile its shaders for it. A kept renderer is the GPU's.
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_one_off_frame_is_the_cpus_and_a_kept_renderer_the_gpus() {
    let ctx = on_gpu();
    let (image, recipe) = opened(&ctx);
    let view = View::Fit(300);
    assert!(
        !ctx.render(&image, &recipe, view, Cancel::NEVER)
            .unwrap()
            .on_gpu()
    );
    let kept = ctx
        .renderer()
        .render(&image, &recipe, view, Cancel::NEVER)
        .unwrap();
    assert!(kept.on_gpu());
}
