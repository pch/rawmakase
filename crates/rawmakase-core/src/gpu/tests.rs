//! The library's GPU: a context's own device, and none. The
//! tests that render on the GPU need a hardware adapter of a backend compiled
//! in, and are ignored; run them with
//! `cargo test -p rawmakase-core --features gpu-vulkan -- --ignored gpu::`
//! (or `gpu-metal`, `gpu-dx12`).
use crate::*;
use std::path::{Path, PathBuf};

fn chart() -> PathBuf {
    Path::new(&std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .join("../../tests/corpus/charts/synthetic-d65.dng")
}

/// A photo of the chart, decoded, and its starting recipe, in `ctx`.
fn opened(ctx: &Context) -> (Image, Recipe) {
    let photo = ctx.open(chart(), Cancel::NEVER).unwrap();
    let image = photo.decode(Decode::Full, Cancel::NEVER).unwrap();
    let defaults = ctx.raw_defaults(&RawDefaults::default());
    let mut recipe = photo.starting_recipe(&defaults).unwrap().recipe;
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
    // A kept renderer, which would be the GPU's.
    let frame = ctx
        .renderer()
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(!frame.on_gpu());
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
    // A kept renderer, which would be the GPU's.
    let frame = ctx
        .renderer()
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
        View::Full,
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

/// A small one-off frame is the CPU's, whatever the context's GPU, since a
/// renderer on the GPU would compile its shaders for it; a kept renderer's
/// is the GPU's. (A one-off over a megapixel goes to the GPU too; no photo
/// in the repository is that large, so that is measured, not tested here.)
#[test]
#[ignore = "needs a hardware GPU adapter of a backend compiled in"]
fn a_small_one_off_frame_is_the_cpus_and_a_kept_renderer_the_gpus() {
    let ctx = on_gpu();
    let (image, recipe) = opened(&ctx);
    // The chart is 970 × 742, under a megapixel even in full.
    let small = ctx
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(!small.on_gpu());
    let kept = ctx
        .renderer()
        .render(&image, &recipe, View::Fit(300), Cancel::NEVER)
        .unwrap();
    assert!(kept.on_gpu());
}
