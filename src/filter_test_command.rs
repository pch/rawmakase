//! Headless `rawmakase extensions test-filter` harness: validates `[[filter]]`
//! manifests, CPU WASM modules, and GPU WGSL shaders (via `naga` AST + loop-budget
//! hardening) and exercises CPU contract tests and GPU-vs-CPU parity.
use anyhow::{Context, Result, bail};
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::filters::{FilterNoticeKind, ResolvedFilters};
use rawmakase_engine::develop::{PreviewRenderer, gpu};
use rawmakase_extensions::protocol::manifest::{FilterScope, FilterStage as ManifestFilterStage};
use rawmakase_filter_runtime::{CompiledFilter, ExtensionStatus, FilterRegistry};
use rawmakase_model::camera_data::{CameraImage, Metadata};
use rawmakase_model::model::filters::{FilterInstance, FilterStage};
use rawmakase_model::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use rawmakase_model::model::recipe::Recipe;
use std::collections::BTreeMap;
use std::path::Path;
use std::sync::Arc;

/// Options for `rawmakase extensions test-filter`.
pub struct Options {
    pub validate_only: bool,
    pub cpu_only: bool,
}

/// Validates and (unless `options.validate_only`) tests every `[[filter]]` in `dir`.
pub fn run(
    dir: &Path,
    options: &Options,
    app_version: &rawmakase_extensions::semver::Version,
) -> Result<()> {
    let manifest_path = dir.join("rawmakase-extension.toml");
    let toml_text = std::fs::read_to_string(&manifest_path)
        .with_context(|| format!("reading {}", manifest_path.display()))?;
    let manifest = rawmakase_extensions::Manifest::parse(&toml_text)
        .with_context(|| format!("parsing {}", manifest_path.display()))?;
    rawmakase_extensions::check_compatible(&manifest, app_version).with_context(|| {
        format!(
            "extension '{}' (api {}, requires rawmakase {}) is not compatible with rawmakase {}",
            manifest.extension.id,
            manifest.extension.api,
            manifest.extension.rawmakase,
            app_version
        )
    })?;
    if manifest.filters.is_empty() {
        bail!(
            "{}: manifest declares no [[filter]] entries",
            manifest_path.display()
        );
    }

    let registry = FilterRegistry::new();
    let mut specs = Vec::with_capacity(manifest.filters.len());
    for spec in &manifest.filters {
        let compiled = CompiledFilter::load_from_dir(
            &manifest.extension.id,
            &manifest.extension.name,
            spec,
            dir,
        )
        .with_context(|| format!("validating filter '{}/{}'", manifest.extension.id, spec.id))?;
        let digest_hex: String = compiled.content_digest[..8]
            .iter()
            .map(|b| format!("{b:02x}"))
            .collect();
        println!(
            "ok  validate {}/{} (stage={:?}, scope={:?}, passes={}, digest={}…)",
            manifest.extension.id,
            spec.id,
            spec.stage,
            spec.scope,
            compiled.passes.len(),
            digest_hex,
        );
        registry.insert(compiled);
        specs.push(spec.clone());
    }

    if options.validate_only {
        return Ok(());
    }

    let image = synthetic_odd_image(293, 277);
    let region = [97, 89, 103, 97];
    let profile =
        rawmakase_model::camera_profiles::CameraProfile::camera_matrix_default(&image.metadata)
            .map(Arc::new);
    let ext_id = manifest.extension.id.clone();
    let ext_name = manifest.extension.name;

    let has_gpu = if options.cpu_only {
        false
    } else {
        gpu::Processor::new(crate::environment::gpu_options()).is_ok()
    };
    if !options.cpu_only && !has_gpu {
        bail!(
            "no GPU adapter available for WGSL parity check (pass --cpu-only to skip GPU parity)"
        );
    }

    for spec in &specs {
        let stage = match spec.stage {
            ManifestFilterStage::Display => FilterStage::Display,
            ManifestFilterStage::Finish => FilterStage::Finish,
        };
        let modes: &[bool] = match spec.scope {
            FilterScope::Global => &[false],
            FilterScope::Mask => &[true],
            FilterScope::Both => &[false, true],
        };
        for &masked in modes {
            let mode_label = if masked { "mask" } else { "global" };
            let instance = FilterInstance {
                instance_id: format!("test-{}-{mode_label}", spec.id),
                extension_id: ext_id.clone(),
                filter_id: spec.id.clone(),
                enabled: true,
                stage,
                params_version: spec.params_version,
                seed: 42,
                params: BTreeMap::new(),
            };

            let mut recipe = Recipe {
                profile: profile.clone(),
                ..Recipe::default()
            };
            if masked {
                recipe.masks.push(MaskGroup {
                    name: "Test Mask".into(),
                    components: vec![MaskComponent {
                        shape: MaskShape::Radial {
                            center: [0.5, 0.5],
                            radii: [0.35, 0.35],
                            angle: 0.0,
                            feather: 0.4,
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
            check_no_faults(&resolved, &spec.id)?;

            // 1. CPU determinism & exact 100% odd-dimension multi-tile region parity.
            let mut cpu_a = PreviewRenderer::default();
            cpu_a.set_filters(resolved.clone());
            let full_a = cpu_a.render(&image, &recipe, 0, None, Cancel::NEVER)?;
            let notices_a = cpu_a.take_filter_notices();
            check_notice_list(&notices_a, &spec.id, "CPU full render")?;

            let mut cpu_b = PreviewRenderer::default();
            cpu_b.set_filters(resolved.clone());
            let full_b = cpu_b.render(&image, &recipe, 0, None, Cancel::NEVER)?;
            if full_a.pixels != full_b.pixels {
                bail!(
                    "filter '{}/{}' ({mode_label}) is not deterministic across repeated CPU renders",
                    ext_id,
                    spec.id
                );
            }

            let reg_cpu = cpu_a.render(&image, &recipe, 0, Some(region), Cancel::NEVER)?;
            let notices_reg = cpu_a.take_filter_notices();
            check_notice_list(&notices_reg, &spec.id, "CPU region render")?;
            let crop_diff = max_region_diff(&full_a, &reg_cpu, region);
            if crop_diff > 1e-4 {
                bail!(
                    "filter '{}/{}' ({mode_label}) failed 100% odd-size tile/region parity (max_diff = {crop_diff:.6} > 1e-4)",
                    ext_id,
                    spec.id
                );
            }

            // 2. Fit scale smoke checks (0.5x and 0.25x).
            for edge in [148u32, 74] {
                let fit = cpu_a.render(&image, &recipe, edge, None, Cancel::NEVER)?;
                let notices_fit = cpu_a.take_filter_notices();
                check_notice_list(&notices_fit, &spec.id, "CPU Fit render")?;
                if !fit
                    .pixels
                    .iter()
                    .all(|p| p[0].is_finite() && p[1].is_finite() && p[2].is_finite())
                {
                    bail!(
                        "filter '{}/{}' ({mode_label}) produced non-finite pixel at Fit edge {edge}",
                        ext_id,
                        spec.id
                    );
                }
            }
            println!(
                "ok  cpu      {}/{} [{mode_label}] (deterministic, odd-region diff={crop_diff:.2e})",
                ext_id, spec.id
            );

            // 3. GPU WGSL vs CPU WASM parity (whole + region) via GPU Display readback.
            //    `Output::Frame(_)` is the authoritative check that the display/filter
            //    pipeline executed on the GPU rather than falling back to CPU pixels.
            if !options.cpu_only {
                let proc = gpu::Processor::new(crate::environment::gpu_options())?;
                let mut gpu_r = PreviewRenderer::with_processor(Ok(proc));
                gpu_r.set_filters(resolved);
                let display = gpu::Display {
                    slot: gpu::Slot::Whole,
                    clipping: rawmakase_model::rendered::ClipOverlay::NONE,
                    monitor: None,
                    navigator: None,
                    thumbnail: None,
                    scope: None,
                    samples: false,
                    pixels: true,
                };
                let whole_out =
                    gpu_r.render_to(&image, &recipe, 0, None, Cancel::NEVER, Some(&display))?;
                let rawmakase_engine::develop::quality::Output::Frame(whole_frame) = whole_out
                else {
                    bail!(
                        "filter '{}/{}' ({mode_label}) GPU whole render fell back to CPU pixels (fallback: {:?})",
                        ext_id,
                        spec.id,
                        gpu_r.fallback_reason()
                    );
                };
                let gpu_notices = gpu_r.take_filter_notices();
                check_notice_list(&gpu_notices, &spec.id, "GPU whole render")?;
                let (gw, gh, gpu_rgba) = whole_frame
                    .pixels
                    .ok_or_else(|| anyhow::anyhow!("GPU whole readback returned no pixels"))?;
                let whole_diff = max_rgba8_vs_rendered_diff(gw, gh, &gpu_rgba, &full_a);
                if whole_diff > 2 {
                    bail!(
                        "filter '{}/{}' ({mode_label}) GPU-vs-CPU whole parity failed (max 8-bit diff = {whole_diff} > 2)",
                        ext_id,
                        spec.id
                    );
                }

                let reg_display = gpu::Display {
                    slot: gpu::Slot::Region,
                    ..display
                };
                let reg_out = gpu_r.render_to(
                    &image,
                    &recipe,
                    0,
                    Some(region),
                    Cancel::NEVER,
                    Some(&reg_display),
                )?;
                let rawmakase_engine::develop::quality::Output::Frame(reg_frame) = reg_out else {
                    bail!(
                        "filter '{}/{}' ({mode_label}) GPU region render fell back to CPU pixels (fallback: {:?})",
                        ext_id,
                        spec.id,
                        gpu_r.fallback_reason()
                    );
                };
                let gpu_reg_notices = gpu_r.take_filter_notices();
                check_notice_list(&gpu_reg_notices, &spec.id, "GPU region render")?;
                let (rw, rh, reg_rgba) = reg_frame
                    .pixels
                    .ok_or_else(|| anyhow::anyhow!("GPU region readback returned no pixels"))?;
                let reg_diff = max_rgba8_vs_rendered_diff(rw, rh, &reg_rgba, &reg_cpu);
                if reg_diff > 2 {
                    bail!(
                        "filter '{}/{}' ({mode_label}) GPU-vs-CPU region parity failed (max 8-bit diff = {reg_diff} > 2)",
                        ext_id,
                        spec.id
                    );
                }
                println!(
                    "ok  gpu      {}/{} [{mode_label}] (whole 8-bit diff={whole_diff}, region 8-bit diff={reg_diff})",
                    ext_id, spec.id
                );
            }
        }
    }
    Ok(())
}

fn check_no_faults(resolved: &ResolvedFilters, filter_id: &str) -> Result<()> {
    check_notice_list(&resolved.notices, filter_id, "resolution")
}

fn check_notice_list(
    notices: &[rawmakase_engine::develop::filters::FilterNotice],
    filter_id: &str,
    phase: &str,
) -> Result<()> {
    for n in notices {
        if n.kind != FilterNoticeKind::DisabledExtension {
            bail!("filter '{filter_id}' failed during {phase}: {}", n.message);
        }
    }
    Ok(())
}

fn max_rgba8_vs_rendered_diff(
    gw: u32,
    gh: u32,
    gpu_rgba: &[u8],
    cpu: &rawmakase_model::rendered::Rendered,
) -> i32 {
    assert_eq!((gw, gh), (cpu.width, cpu.height));
    let cpu_rgb8 = cpu.rgb8();
    let mut max_diff = 0i32;
    for i in 0..(gw * gh) as usize {
        for c in 0..3 {
            let d = (gpu_rgba[i * 4 + c] as i32 - cpu_rgb8[i * 3 + c] as i32).abs();
            max_diff = max_diff.max(d);
        }
    }
    max_diff
}

fn max_region_diff(
    full: &rawmakase_model::rendered::Rendered,
    reg: &rawmakase_model::rendered::Rendered,
    [rx, ry, rw, rh]: [u32; 4],
) -> f32 {
    assert_eq!((reg.width, reg.height), (rw, rh));
    let mut max_d = 0.0f32;
    for y in 0..rh {
        for x in 0..rw {
            let pa = full.pixels[((ry + y) * full.width + (rx + x)) as usize];
            let pb = reg.pixels[(y * rw + x) as usize];
            max_d = max_d
                .max((pa[0] - pb[0]).abs())
                .max((pa[1] - pb[1]).abs())
                .max((pa[2] - pb[2]).abs());
        }
    }
    max_d
}

fn synthetic_odd_image(width: u32, height: u32) -> Arc<CameraImage> {
    let mut pixels = Vec::with_capacity((width * height) as usize);
    for y in 0..height {
        let fy = y as f32 / (height - 1).max(1) as f32;
        for x in 0..width {
            let fx = x as f32 / (width - 1).max(1) as f32;
            let checker = if ((x / 11) + (y / 13)) % 2 == 0 {
                0.08
            } else {
                -0.04
            };
            let r = (0.12 + 0.65 * fx + checker).clamp(0.02, 0.95);
            let g = (0.14 + 0.55 * fy - checker * 0.5).clamp(0.02, 0.95);
            let b = (0.18 + 0.45 * (1.0 - fx) * fy + checker * 0.3).clamp(0.02, 0.95);
            pixels.push([r, g, b]);
        }
    }
    Arc::new(CameraImage {
        width,
        height,
        recovered: Default::default(),
        pixels: pixels.into(),
        metadata: Metadata {
            width,
            height,
            wb: [1.0; 3],
            daylight_wb: [1.0; 3],
            matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            cam_xyz: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    })
}
