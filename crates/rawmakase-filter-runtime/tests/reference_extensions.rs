//! End-to-end tests for the three non-bundled reference filter extensions in
//! `extensions/example/filters/`:
//!
//! 1. `portrait-skin`: masked 4-pass `scale-div = 2` Oklab even-tone + smooth +
//!    hue shift (`mask-blend = "kernel"`, zero cross-boundary color bleeding).
//! 2. `film-halation`: global 4-pass `scale-div = 4` red-orange highlight halation
//!    (odd-size 100% region parity, Fit parity, HDR highlight response).
//! 3. `analog-grain`: `finish`-stage 1-pass deterministic grain with `toggle` and
//!    256-sample `curve` response LUT (`scope = "both"`, `mask-blend = "auto"`).
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::filters::{CpuApplyArgs, FilterNoticeKind};
use rawmakase_engine::develop::{PreviewRenderer, gpu};
use rawmakase_extension_protocol::manifest::{FilterScope, FilterStage as ProtoStage, Manifest};
use rawmakase_filter_runtime::{CompiledFilter, ExtensionStatus, FilterRegistry};
use rawmakase_model::camera_data::{CameraImage, Metadata};
use rawmakase_model::model::filters::{FilterInstance, FilterStage};
use rawmakase_model::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use rawmakase_model::model::recipe::Recipe;
use serde_json::json;
use std::collections::BTreeMap;
use std::path::PathBuf;
use std::process::Command;
use std::sync::{Arc, OnceLock};

fn workspace_root() -> PathBuf {
    PathBuf::from(std::env::var("CARGO_MANIFEST_DIR").expect("CARGO_MANIFEST_DIR"))
        .parent()
        .expect("crates/")
        .parent()
        .expect("workspace root")
        .to_path_buf()
}

fn sdk_wasm_rlib() -> &'static PathBuf {
    static RLIB: OnceLock<PathBuf> = OnceLock::new();
    RLIB.get_or_init(|| {
        let out_dir =
            std::env::temp_dir().join(format!("rawmakase-ref-filters-{}", std::process::id()));
        std::fs::create_dir_all(&out_dir).expect("create temp dir for wasm builds");
        let rlib = out_dir.join("librawmakase_extension.rlib");
        let sdk_lib = workspace_root().join("crates/rawmakase-extension/src/lib.rs");
        let status = Command::new("rustc")
            .args([
                "--edition=2024",
                "--crate-type=rlib",
                "--crate-name=rawmakase_extension",
                "--target=wasm32-unknown-unknown",
                "-C",
                "opt-level=2",
                "-C",
                "target-feature=+simd128",
                "-o",
            ])
            .arg(&rlib)
            .arg(&sdk_lib)
            .status()
            .expect("invoke rustc for rawmakase-extension wasm32 rlib");
        assert!(
            status.success(),
            "compiling rawmakase-extension for wasm32-unknown-unknown failed"
        );
        rlib
    })
}

fn load_reference_extension(rel_dir: &str) -> (Manifest, CompiledFilter) {
    let dir = workspace_root()
        .join("extensions/example/filters")
        .join(rel_dir);
    let toml_text =
        std::fs::read_to_string(dir.join("rawmakase-extension.toml")).expect("read manifest");
    let manifest = Manifest::parse(&toml_text).expect("parse api=5 filter manifest");
    assert_eq!(manifest.filters.len(), 1);
    let spec = &manifest.filters[0];

    let rlib = sdk_wasm_rlib();
    let wasm_out = rlib
        .parent()
        .expect("temp dir")
        .join(format!("{rel_dir}.wasm"));
    let status = Command::new("rustc")
        .args([
            "--edition=2024",
            "--crate-type=cdylib",
            "--target=wasm32-unknown-unknown",
            "-C",
            "opt-level=2",
            "-C",
            "target-feature=+simd128",
            "--extern",
        ])
        .arg(format!("rawmakase_extension={}", rlib.display()))
        .arg("-o")
        .arg(&wasm_out)
        .arg(dir.join("src/lib.rs"))
        .status()
        .expect("invoke rustc for reference filter wasm");
    assert!(
        status.success(),
        "compiling reference filter {rel_dir} to wasm32 failed"
    );

    let wasm_bytes = std::fs::read(&wasm_out).expect("read compiled wasm");
    let wgsl_source = std::fs::read_to_string(dir.join(&spec.gpu)).expect("read wgsl");
    let compiled = CompiledFilter::compile_from_bytes(
        &manifest.extension.id,
        &manifest.extension.name,
        spec,
        &wasm_bytes,
        &wgsl_source,
    )
    .unwrap_or_else(|e| panic!("compiling reference filter {rel_dir}: {e:#}"));

    (manifest, compiled)
}

fn synthetic_camera_image(w: u32, h: u32) -> CameraImage {
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let fy = y as f32 / (h - 1).max(1) as f32;
        for x in 0..w {
            let fx = x as f32 / (w - 1).max(1) as f32;
            let ripple = ((x as f32 * 0.45).sin() * (y as f32 * 0.35).cos()) * 0.04;
            let spot =
                if (x as i32 - (w as i32 / 3)).pow(2) + (y as i32 - (h as i32 / 3)).pow(2) < 36 {
                    0.85
                } else {
                    0.0
                };
            pixels.push([
                (0.14 + 0.36 * fx + ripple + spot).clamp(0.01, 0.99),
                (0.10 + 0.24 * fy - ripple * 0.5 + spot).clamp(0.01, 0.99),
                (0.08 + 0.18 * (1.0 - fx) + spot * 0.9).clamp(0.01, 0.99),
            ]);
        }
    }
    CameraImage {
        width: w,
        height: h,
        recovered: Default::default(),
        pixels: pixels.into(),
        metadata: Metadata::default(),
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

fn map_stage(s: ProtoStage) -> FilterStage {
    match s {
        ProtoStage::Display => FilterStage::Display,
        ProtoStage::Finish => FilterStage::Finish,
    }
}

fn assert_no_faults(notices: &[rawmakase_engine::develop::filters::FilterNotice], ctx: &str) {
    for n in notices {
        assert_eq!(
            n.kind,
            FilterNoticeKind::DisabledExtension,
            "unexpected fault during {ctx}: {:?}",
            n
        );
    }
}

fn assert_gpu_and_cpu_region_parity(
    manifest: &Manifest,
    compiled: CompiledFilter,
    params: BTreeMap<String, serde_json::Value>,
) {
    let ext_id = manifest.extension.id.clone();
    let ext_name = manifest.extension.name.clone();
    let spec = &manifest.filters[0];

    let registry = FilterRegistry::new();
    registry.insert(compiled);

    let instance = FilterInstance {
        instance_id: format!("ref-{}", spec.id),
        extension_id: ext_id.clone(),
        filter_id: spec.id.clone(),
        enabled: true,
        stage: map_stage(spec.stage),
        params_version: spec.params_version,
        seed: 77,
        params,
    };

    let mut recipe = Recipe::default();
    if spec.scope == FilterScope::Mask {
        recipe.masks.push(MaskGroup {
            name: "Subject".into(),
            components: vec![MaskComponent {
                shape: MaskShape::Radial {
                    center: [0.5, 0.5],
                    radii: [0.35, 0.35],
                    angle: 0.0,
                    feather: 0.35,
                },
                op: MaskOp::Add,
                invert: false,
                opacity: 1.0,
                invert_after: false,
            }],
            amount: 1.0,
            filters: vec![instance],
            ..Default::default()
        });
    } else {
        recipe.filters.push(instance);
    }

    let resolved = Arc::new(registry.resolve_filters(&recipe, &|id| {
        if id == ext_id {
            ExtensionStatus::Enabled {
                extension_name: ext_name.clone(),
            }
        } else {
            ExtensionStatus::Missing
        }
    }));
    assert!(
        resolved.notices.is_empty(),
        "unexpected resolve notices for {}: {:?}",
        spec.id,
        resolved.notices
    );

    let image = synthetic_camera_image(131, 97);
    let region = [17u32, 13, 67, 53];

    // 1. CPU full render + odd-dimension 100% region parity.
    let mut cpu = PreviewRenderer::default();
    cpu.set_filters(resolved.clone());
    let full = cpu
        .render(&image, &recipe, 0, None, Cancel::NEVER)
        .expect("cpu full render");
    assert_no_faults(&cpu.take_filter_notices(), &format!("{} cpu full", spec.id));

    let crop = cpu
        .render(&image, &recipe, 0, Some(region), Cancel::NEVER)
        .expect("cpu region render");
    assert_no_faults(
        &cpu.take_filter_notices(),
        &format!("{} cpu region", spec.id),
    );

    let mut max_region_diff = 0.0f32;
    for ry in 0..region[3] {
        for rx in 0..region[2] {
            let pa = full.pixels[((region[1] + ry) * full.width + (region[0] + rx)) as usize];
            let pb = crop.pixels[(ry * crop.width + rx) as usize];
            for ch in 0..3 {
                max_region_diff = max_region_diff.max((pa[ch] - pb[ch]).abs());
            }
        }
    }
    assert!(
        max_region_diff < 1e-4,
        "{}: odd-size CPU full vs region max channel diff {max_region_diff:.6} >= 1e-4",
        spec.id
    );

    // 2. Fit-scale render executes cleanly without faults.
    let fit = cpu
        .render(&image, &recipe, 64, None, Cancel::NEVER)
        .expect("cpu fit render");
    assert_eq!(fit.width, 64);
    assert_no_faults(&cpu.take_filter_notices(), &format!("{} cpu fit", spec.id));

    // 3. GPU WGSL vs CPU WASM parity when a GPU adapter is available.
    if let Ok(proc) = gpu::Processor::new(&gpu::Options::default()) {
        let mut gpu_r = PreviewRenderer::with_processor(Ok(proc));
        gpu_r.set_filters(resolved);
        let gpu_img = gpu_r
            .render(&image, &recipe, 0, None, Cancel::NEVER)
            .expect("gpu full render");
        assert_no_faults(
            &gpu_r.take_filter_notices(),
            &format!("{} gpu full", spec.id),
        );
        assert_eq!((gpu_img.width, gpu_img.height), (full.width, full.height));
        let mut max_gpu_diff = 0.0f32;
        for (g, c) in gpu_img.pixels.iter().zip(&full.pixels) {
            for ch in 0..3 {
                max_gpu_diff = max_gpu_diff.max((g[ch] - c[ch]).abs());
            }
        }
        assert!(
            max_gpu_diff <= 2e-3,
            "{}: GPU WGSL vs CPU WASM max channel diff {max_gpu_diff:.6} > 2e-3",
            spec.id
        );
    }
}

#[test]
fn reference_portrait_skin_zero_edge_bleed_and_parity() {
    let (manifest, compiled) = load_reference_extension("portrait-skin");

    // Direct kernel-level zero-edge-bleed proof:
    // Left half [0..48) is uniform warm skin with mask=1.0, right half [48..97)
    // is pitch black with mask=0.0. Even with a 4-pass scale-div=2 blur (reach=8),
    // premultiplied mask normalization must produce ZERO black bleed into the skin
    // right at x=47 and ZERO skin bleed into x=48!
    let w = 97usize;
    let h = 65usize;
    let skin = [0.55f32, 0.34, 0.24];
    let mut src = vec![0.0f32; w * h * 4];
    let mut mask = vec![0.0f32; w * h];
    for y in 0..h {
        for x in 0..w {
            let p = y * w + x;
            src[p * 4 + 3] = 1.0;
            if x < 48 {
                src[p * 4] = skin[0];
                src[p * 4 + 1] = skin[1];
                src[p * 4 + 2] = skin[2];
                mask[p] = 1.0;
            }
        }
    }

    let mut params = BTreeMap::new();
    params.insert("smoothing".into(), json!(80.0));
    params.insert("evenness".into(), json!(100.0));
    params.insert("hue-shift".into(), json!(0.0));
    let packed = rawmakase_filter_kernel::pack_params(&compiled.manifest, &params)
        .expect("pack portrait-skin params");

    let out = compiled
        .cpu_adapter
        .apply_tiled(
            CpuApplyArgs {
                passes: &compiled.passes,
                num_buffers: compiled.manifest.buffers.len(),
                params_bytes: &packed.bytes,
                src: &src,
                mask: Some(&mask),
                width: w,
                height: h,
                origin: [0, 0],
                full_size: [w as u32, h as u32],
                photo_size: [w as u32, h as u32],
                render_scale: 1.0,
                seed: 1,
                is_hdr: false,
                mask_amount: 1.0,
                mask_blend: rawmakase_engine::develop::filters::MaskBlend::Kernel,
                filter_index: 0,
            },
            Cancel::NEVER,
        )
        .expect("apply portrait-skin");

    // Outside mask (x = 48): must stay exact black.
    let outside = (32 * w + 48) * 4;
    assert_eq!(&out[outside..outside + 3], &[0.0, 0.0, 0.0]);

    // Inside mask right at the boundary (x = 47) vs deep interior (x = 16):
    // must be virtually identical (zero black bleed across mask boundary).
    let edge = (32 * w + 47) * 4;
    let interior = (32 * w + 16) * 4;
    for ch in 0..3 {
        assert!(
            (out[edge + ch] - out[interior + ch]).abs() < 1e-3,
            "cross-boundary bleed on channel {ch}: edge={} interior={}",
            out[edge + ch],
            out[interior + ch]
        );
        assert!(
            (out[edge + ch] - skin[ch]).abs() < 1e-3,
            "uniform skin drifted on channel {ch}: got {} expected {}",
            out[edge + ch],
            skin[ch]
        );
    }

    // Full engine CPU odd-region + Fit + GPU WGSL parity with non-zero hue shift.
    params.insert("hue-shift".into(), json!(12.0));
    assert_gpu_and_cpu_region_parity(&manifest, compiled, params);
}

#[test]
fn reference_film_halation_spread_and_parity() {
    let (manifest, compiled) = load_reference_extension("film-halation");

    // Direct kernel test: bright HDR dot at center spreads warm red-orange glow outward.
    let w = 64usize;
    let h = 64usize;
    let mut src = vec![0.1f32; w * h * 4];
    for p in 0..(w * h) {
        src[p * 4 + 3] = 1.0;
    }
    for y in 28..36 {
        for x in 28..36 {
            let p = (y * w + x) * 4;
            src[p] = 2.5;
            src[p + 1] = 2.5;
            src[p + 2] = 2.5;
        }
    }
    let params = BTreeMap::new();
    let packed = rawmakase_filter_kernel::pack_params(&compiled.manifest, &params)
        .expect("pack halation params");
    let out = compiled
        .cpu_adapter
        .apply_tiled(
            CpuApplyArgs {
                passes: &compiled.passes,
                num_buffers: compiled.manifest.buffers.len(),
                params_bytes: &packed.bytes,
                src: &src,
                mask: None,
                width: w,
                height: h,
                origin: [0, 0],
                full_size: [w as u32, h as u32],
                photo_size: [w as u32, h as u32],
                render_scale: 1.0,
                seed: 1,
                is_hdr: true,
                mask_amount: 1.0,
                mask_blend: rawmakase_engine::develop::filters::MaskBlend::Auto,
                filter_index: 0,
            },
            Cancel::NEVER,
        )
        .expect("apply halation");

    // 6 pixels away from highlight edge (x=42, y=32): warm red-orange halo above 0.1 base.
    let halo = (32 * w + 42) * 4;
    assert!(
        out[halo] > 0.11 && out[halo] > out[halo + 1] && out[halo + 1] > out[halo + 2],
        "expected warm red-orange halation halo, got {:?}",
        &out[halo..halo + 3]
    );

    assert_gpu_and_cpu_region_parity(&manifest, compiled, params);
}

#[test]
fn reference_analog_grain_curve_mask_and_parity() {
    let (manifest, compiled) = load_reference_extension("analog-grain");

    // Verify curve modulation: midtone (0.5, response=1.0) gets stronger grain variance
    // than shadows (0.05, response~0.28), and monochrome produces equal RGB deltas.
    let w = 64usize;
    let h = 32usize;
    let mut src = vec![0.0f32; w * h * 4];
    for y in 0..h {
        let v = if y < 16 { 0.5 } else { 0.05 };
        for x in 0..w {
            let p = (y * w + x) * 4;
            src[p] = v;
            src[p + 1] = v;
            src[p + 2] = v;
            src[p + 3] = 1.0;
        }
    }
    let mut params = BTreeMap::new();
    params.insert("amount".into(), json!(60.0));
    params.insert("monochrome".into(), json!(true));
    let packed = rawmakase_filter_kernel::pack_params(&compiled.manifest, &params)
        .expect("pack grain params");
    let out = compiled
        .cpu_adapter
        .apply_tiled(
            CpuApplyArgs {
                passes: &compiled.passes,
                num_buffers: compiled.manifest.buffers.len(),
                params_bytes: &packed.bytes,
                src: &src,
                mask: None,
                width: w,
                height: h,
                origin: [0, 0],
                full_size: [w as u32, h as u32],
                photo_size: [w as u32, h as u32],
                render_scale: 1.0,
                seed: 99,
                is_hdr: false,
                mask_amount: 1.0,
                mask_blend: rawmakase_engine::develop::filters::MaskBlend::Auto,
                filter_index: 0,
            },
            Cancel::NEVER,
        )
        .expect("apply analog-grain");

    let mut mid_var = 0.0f32;
    let mut dark_var = 0.0f32;
    for y in 0..h {
        for x in 0..w {
            let p = (y * w + x) * 4;
            let base = if y < 16 { 0.5 } else { 0.05 };
            let dr = out[p] - base;
            let dg = out[p + 1] - base;
            let db = out[p + 2] - base;
            assert!(
                (dr - dg).abs() < 1e-6 && (dr - db).abs() < 1e-6,
                "monochrome grain must apply equal RGB delta"
            );
            if y < 16 {
                mid_var += dr * dr;
            } else {
                dark_var += dr * dr;
            }
        }
    }
    assert!(
        mid_var > dark_var * 4.0,
        "response curve should modulate midtones ({mid_var}) far above shadows ({dark_var})"
    );

    // Test color grain mode through the full engine CPU + GPU parity harness.
    params.insert("monochrome".into(), json!(false));
    assert_gpu_and_cpu_region_parity(&manifest, compiled, params);
}
