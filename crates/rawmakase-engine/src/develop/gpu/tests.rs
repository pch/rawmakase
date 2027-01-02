use super::*;
use crate::develop::masks::local::LocalDeltas;
use std::sync::atomic::{AtomicBool, Ordering};

#[test]
fn windows_leaves_vulkan_out_while_directx_works() {
    // Intel's Vulkan driver crashed the app at launch where DirectX 12 worked (#623).
    let mut tried = Vec::new();
    let dxc = wgpu::Dx12Compiler::DynamicDxc {
        dxc_path: "/app/dxcompiler.dll".into(),
    };
    let choice = choose_windows(
        true,
        wgpu::Backends::all(),
        dxc,
        true,
        |backends, compiler| {
            tried.push((
                backends,
                matches!(compiler, wgpu::Dx12Compiler::DynamicDxc { .. }),
            ));
            true
        },
    );
    assert_eq!(choice.0, wgpu::Backends::DX12 | wgpu::Backends::GL);
    assert!(matches!(choice.1, wgpu::Dx12Compiler::DynamicDxc { .. }));
    assert_eq!(tried, [(wgpu::Backends::DX12, true)]);
}

#[test]
fn windows_retries_directx_with_fxc_when_bundled_dxc_fails() {
    // On Shader Model 5.1 drivers (where wgpu hides adapters under DXC) or a
    // damaged bundled DLL, fall back to FXC on DirectX 12 instead of probing
    // Vulkan (#623) or dropping GPU compute on OpenGL.
    let mut tried = Vec::new();
    let dxc = wgpu::Dx12Compiler::DynamicDxc {
        dxc_path: "/app/dxcompiler.dll".into(),
    };
    let choice = choose_windows(
        true,
        wgpu::Backends::all(),
        dxc,
        true,
        |backends, compiler| {
            let is_fxc = matches!(compiler, wgpu::Dx12Compiler::Fxc);
            tried.push((backends, is_fxc));
            backends == wgpu::Backends::DX12 && is_fxc
        },
    );
    assert_eq!(choice.0, wgpu::Backends::DX12 | wgpu::Backends::GL);
    assert!(matches!(choice.1, wgpu::Dx12Compiler::Fxc));
    assert_eq!(
        tried,
        [(wgpu::Backends::DX12, false), (wgpu::Backends::DX12, true)]
    );
}

#[test]
fn windows_skips_fxc_retry_when_compiler_is_explicitly_overridden() {
    let mut tried = Vec::new();
    let dxc = wgpu::Dx12Compiler::default_dynamic_dxc();
    let choice = choose_windows(
        true,
        wgpu::Backends::all(),
        dxc,
        false,
        |backends, compiler| {
            tried.push((backends, matches!(compiler, wgpu::Dx12Compiler::Fxc)));
            backends == wgpu::Backends::VULKAN
        },
    );
    assert_eq!(choice.0, wgpu::Backends::VULKAN | wgpu::Backends::GL);
    assert_eq!(
        tried,
        [
            (wgpu::Backends::DX12, false),
            (wgpu::Backends::VULKAN, false)
        ]
    );
}

#[test]
fn windows_moves_on_from_a_backend_whose_device_fails() {
    // A driver refusing DirectX 12's device ended the app at launch (#768).
    use wgpu::Backends;
    let chosen = |working: Backends| {
        choose_windows(
            true,
            wgpu::Backends::all(),
            wgpu::Dx12Compiler::Fxc,
            true,
            |backends, _| working.contains(backends),
        )
        .0
    };
    assert_eq!(
        chosen(Backends::VULKAN | Backends::GL),
        Backends::VULKAN | Backends::GL
    );
    assert_eq!(chosen(Backends::GL), Backends::GL);
    assert_eq!(chosen(Backends::empty()), Backends::DX12 | Backends::GL);
}

#[test]
fn other_systems_keep_their_backends_without_trying_them() {
    let given = wgpu::Backends::VULKAN | wgpu::Backends::METAL;
    let elsewhere = choose_windows(false, given, wgpu::Dx12Compiler::default(), true, |_, _| {
        panic!("tried a device")
    });
    assert_eq!(elsewhere.0, given);
}

#[test]
fn windows_loads_dxc_only_by_absolute_path_from_the_folder_given() {
    let root = std::env::temp_dir().join(format!(
        "rawmakase-dxc-test-{}-{}",
        std::process::id(),
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_nanos()
    ));
    let expected = root.join("dxcompiler.dll");

    // Without a bundled DLL in the folder, fall back to FXC rather than
    // wgpu's Auto, which would search PATH (#1254).
    assert!(matches!(
        dx12_compiler(true, Some(&root), |p| p.is_file()),
        wgpu::Dx12Compiler::Fxc
    ));

    // A directory with the DLL's name is ignored.
    std::fs::create_dir_all(&expected).unwrap();
    assert!(matches!(
        dx12_compiler(true, Some(&root), |p| p.is_file()),
        wgpu::Dx12Compiler::Fxc
    ));
    std::fs::remove_dir(&expected).unwrap();

    // A file in the folder is loaded by its exact absolute path.
    std::fs::write(&expected, b"dxc").unwrap();
    match dx12_compiler(true, Some(&root), |p| p.is_file()) {
        wgpu::Dx12Compiler::DynamicDxc { dxc_path } => {
            assert_eq!(std::path::Path::new(&dxc_path), expected.as_path());
            assert!(std::path::Path::new(&dxc_path).is_absolute());
        }
        other => panic!("expected DynamicDxc from the folder, got {other:?}"),
    }
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
fn windows_never_passes_a_relative_dxc_path_and_other_systems_skip_probing() {
    // A missing or relative folder falls back to FXC so Windows never searches
    // PATH for a bare "dxcompiler.dll".
    assert!(matches!(
        dx12_compiler(true, None, |_| true),
        wgpu::Dx12Compiler::Fxc
    ));
    assert!(matches!(
        dx12_compiler(true, Some(std::path::Path::new("app")), |_| true),
        wgpu::Dx12Compiler::Fxc
    ));
    assert!(matches!(
        dx12_compiler(
            false,
            Some(&std::env::temp_dir().join("rawmakase")),
            |_| panic!("probed filesystem on non-Windows")
        ),
        wgpu::Dx12Compiler::Auto
    ));
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_clarity_reconstructs_fine_edges_like_the_cpu() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
    };
    use crate::{
        develop::masks::MaskWeights,
        model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
    };
    use std::sync::Arc;
    let (w, h) = (1024, 32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                // A one-pixel rail is finer than the measurement grid. Both sides,
                // different brightnesses and the floor exercise reconstruction.
                let x = i % w;
                let level = if x % 64 == 31 {
                    0.6
                } else if x < w / 2 {
                    0.08
                } else {
                    0.00001
                };
                [level; 3]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: w,
        height: h,
        pixels: image.pixels.to_vec(),
        positions: (0..w * h)
            .map(|i| [(i % w) as f32, (i / w) as f32])
            .collect(),
    });
    let mut recipe = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    // Reusing the processor while crossing zero also checks the absent/present
    // coefficient tables and changing slider positions in the cached path.
    for amount in [1., 0., -1., -0.75, -0.5, -0.25, 0.25, 0.5, 0.75, 1.] {
        recipe.effects.clarity = amount;
        for adjust in [
            None,
            Some(LocalAdjust {
                exposure: 2.,
                ..Default::default()
            }),
            Some(LocalAdjust {
                temperature: 0.5,
                ..Default::default()
            }),
            Some(LocalAdjust {
                color: [30. / 360., 0.8],
                ..Default::default()
            }),
            Some(LocalAdjust {
                shadows: 0.8,
                exposure: 1.5,
                ..Default::default()
            }),
        ] {
            recipe.masks = adjust
                .map(|adjust| {
                    vec![MaskGroup {
                        adjust,
                        components: vec![MaskComponent::new(MaskShape::Linear {
                            from: [0.5, -2.],
                            to: [0.5, -1.],
                        })],
                        ..Default::default()
                    }]
                })
                .unwrap_or_default();
            let weights = adjust.map(|adjust| {
                MaskWeights::new(
                    vec![adjust.delta(1.)],
                    Arc::new(vec![255; image.pixels.len()]),
                )
            });
            let mut params = pixel_params(source, &recipe).expect("supported recipe");
            if let Some(weights) = &weights {
                assert!(params.set_masks(source, &recipe, Some(weights)));
            }
            let expected = develop_samples(
                source,
                &recipe,
                &samples,
                Cancel::new(&cancel),
                weights.as_ref(),
            )?;
            let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
            let max = actual
                .pixels
                .iter()
                .flatten()
                .zip(expected.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0., f32::max);
            assert!(
                max < 1e-4,
                "Clarity {amount}, {adjust:?}: CPU/GPU difference {max}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_measured_tails_match_cpu_globally_and_in_masks() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{
            masks::MaskWeights,
            pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
        },
        model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
    };
    use std::sync::Arc;
    let metadata = Metadata {
        width: 240,
        height: 240,
        wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let image = CameraImage {
        width: 240,
        height: 240,
        pixels: (0..240 * 240)
            .map(|i| {
                let (x, y) = (i % 240, i / 240);
                let radius = (x as f32 - 120.).hypot(y as f32 - 120.);
                // 10 stops over the background, past the Highlights table's top (7);
                // the left half in 2-pixel stripes, where the tail reads the fine mean.
                let stripe = x < 120 && y / 2 % 2 == 0;
                let level = if stripe { 0. } else { (45. - radius) / 25. };
                [(-7. + 10. * level.clamp(0., 1.)).exp2(); 3]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: 240,
        height: 240,
        pixels: image.pixels.to_vec(),
        positions: (0..240 * 240)
            .map(|i| [(i % 240) as f32, (i / 240) as f32])
            .collect(),
    });
    let base = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    for adjust in [
        LocalAdjust {
            highlights: -1.,
            ..Default::default()
        },
        LocalAdjust {
            highlights: -0.75,
            ..Default::default()
        },
        LocalAdjust {
            highlights: -0.5,
            ..Default::default()
        },
        LocalAdjust {
            shadows: -1.,
            ..Default::default()
        },
        LocalAdjust {
            shadows: 1.,
            ..Default::default()
        },
        // Both together, in each sign combination and at unequal amounts: each curve
        // is blended toward its extreme (`local_tone_rule::Pair`).
        LocalAdjust {
            shadows: 0.8,
            highlights: -0.6,
            ..Default::default()
        },
        LocalAdjust {
            shadows: -0.5,
            highlights: 1.,
            ..Default::default()
        },
        LocalAdjust {
            shadows: 1.,
            highlights: 0.25,
            ..Default::default()
        },
        LocalAdjust {
            shadows: -0.3,
            highlights: -0.9,
            ..Default::default()
        },
        LocalAdjust {
            dehaze: -1.,
            ..Default::default()
        },
    ] {
        for masked in [false, true] {
            let mut recipe = base.clone();
            let weights = masked.then(|| {
                MaskWeights::new(
                    vec![adjust.delta(1.)],
                    Arc::new(vec![255; image.pixels.len()]),
                )
            });
            if masked {
                recipe.masks = vec![MaskGroup {
                    adjust,
                    components: vec![MaskComponent::new(MaskShape::Linear {
                        from: [0.5, -2.],
                        to: [0.5, -1.],
                    })],
                    ..Default::default()
                }];
            } else {
                recipe.highlights = adjust.highlights;
                recipe.shadows = adjust.shadows;
                recipe.effects.dehaze = adjust.dehaze;
            }
            let mut params = pixel_params(source, &recipe).expect("supported recipe");
            if let Some(weights) = &weights {
                assert!(params.set_masks(source, &recipe, Some(weights)));
            }
            let expected = develop_samples(
                source,
                &recipe,
                &samples,
                Cancel::new(&cancel),
                weights.as_ref(),
            )?;
            let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
            let max = actual
                .pixels
                .iter()
                .flatten()
                .zip(expected.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0., f32::max);
            assert!(max < 1e-4, "masked {masked}, {adjust:?}: max {max}");
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_matches_cpu_finishing_and_reuses_buffers() -> Result<()> {
    let mut gpu = Processor::new(&Default::default())?;
    eprintln!("GPU: {}", gpu.name());
    let cancel = AtomicBool::new(false);
    for (w, h) in [(97, 63), (1, 33), (33, 1), (1, 1)] {
        let image = Rendered {
            width: w,
            height: h,
            pixels: (0..w * h)
                .map(|i| {
                    let x = (i % w) as f32 / w as f32;
                    let y = (i / w) as f32 / h as f32;
                    [x, y, if i % 7 < 3 { 0.03 } else { 0.96 }]
                })
                .collect(),
        };
        for amount in [0., 0.7] {
            for max_edge in [0, 1, 17, 90] {
                // A reduced decode's photo scale takes the sigma below half a pixel.
                for (radius, scale) in [(0.5, 1.), (3., 1.), (0.5, 0.5), (1., 0.5)] {
                    let recipe = Recipe {
                        sharpening: amount,
                        sharpening_radius: radius,
                        sharpening_masking: 0.6,
                        sharpening_detail: 0.8,
                        ..Recipe::default()
                    };
                    let sigma = crate::develop::sharpening::Sharpener::new(&recipe).sigma * scale;
                    let mut expected = image.clone();
                    crate::develop::quality::sharpen_at(&mut expected, &recipe, sigma).unwrap();
                    let expected = crate::develop::quality::resize(expected, max_edge);
                    for _ in 0..2 {
                        let actual =
                            gpu.finish(&image, &recipe, sigma, max_edge, Cancel::new(&cancel))?;
                        assert_eq!(
                            (actual.width, actual.height),
                            (expected.width, expected.height)
                        );
                        let error = actual
                            .pixels
                            .iter()
                            .flatten()
                            .zip(expected.pixels.iter().flatten())
                            .map(|(a, b)| (a - b).abs())
                            .fold(0f32, f32::max);
                        assert!(
                            error < 2e-5,
                            "{w}x{h}, edge={max_edge}, amount={amount}, radius={radius}, scale={scale}: {error}"
                        );
                    }
                }
            }
        }
    }
    cancel.store(true, Ordering::Relaxed);
    let image = Rendered {
        width: 1,
        height: 1,
        pixels: vec![[0.5; 3]],
    };
    assert!(
        gpu.finish(&image, &Recipe::default(), 1., 1, Cancel::new(&cancel))
            .is_err()
    );
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_preview_preserves_regions_spatial_effects_and_falls_back() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        develop::PreviewRenderer,
    };
    let image = CameraImage {
        width: 137,
        height: 91,
        pixels: (0..137 * 91)
            .map(|i| {
                let x = (i % 137) as f32 / 137.;
                let y = (i / 137) as f32 / 91.;
                [x * 1.2, y * 0.8, 0.2 + x * y]
            })
            .collect(),
        metadata: Metadata {
            width: 137,
            height: 91,
            wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    assert!(
        renderer.adapter_name().is_some(),
        "{:?}",
        renderer.fallback_reason()
    );
    let cancel = AtomicBool::new(false);
    for spatial in [false, true] {
        for region in [None, Some([3, 2, 29, 41])] {
            let mut recipe = Recipe {
                exposure: 0.3,
                shadows: 0.2,
                sharpening_radius: 3.,
                rotation: 1,
                crop: [0.1, 0.05, 0.9, 0.95],
                ..Default::default()
            };
            if spatial {
                recipe.effects.grain = 0.4;
                recipe.effects.vignette = -0.3;
            }
            // Reduced Fit sizes render from the pyramid on the CPU; full size and
            // regions use GPU finishing.
            let expected = super::super::quality::render(
                &image,
                &recipe.checked()?,
                0,
                region,
                Cancel::new(&cancel),
            )?;
            let actual = renderer.render(&image, &recipe, 0, region, Cancel::new(&cancel))?;
            assert_eq!(renderer.used_gpu(), !spatial || region.is_none());
            assert_eq!(
                (actual.width, actual.height),
                (expected.width, expected.height)
            );
            let error = actual
                .pixels
                .iter()
                .flatten()
                .zip(expected.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(
                error < 2e-5,
                "spatial={spatial}, region={region:?}, max error={error}"
            );
        }
    }
    // A failed backend is disabled rather than retried on every interaction.
    let invalid = Rendered {
        width: 2,
        height: 1,
        pixels: vec![[0.5; 3]],
    };
    assert!(
        renderer
            .finish(&invalid, &Recipe::default(), 1., 0, Cancel::new(&cancel))
            .is_none()
    );
    assert!(renderer.adapter_name().is_none());
    assert!(renderer.fallback_reason().is_some());
    let recipe = Recipe::default();
    let expected =
        super::super::quality::render(&image, &recipe.checked()?, 0, None, Cancel::NEVER)?;
    let actual = renderer.render(&image, &recipe, 0, None, Cancel::new(&cancel))?;
    assert_eq!(actual.pixels, expected.pixels);
    assert!(!renderer.used_gpu());
    Ok(())
}

/// An image too large to finish on the device (beyond its buffers, then its
/// dispatches) is left to the CPU, and the GPU stays on for the next one: the
/// check is made before the GPU is asked, on the image's size alone.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_image_too_large_to_finish_keeps_the_gpu() {
    let mut p = crate::develop::PreviewRenderer::with_gpu(&Default::default());
    assert!(p.gpu().is_some(), "{:?}", p.fallback_reason());
    let cancel = AtomicBool::new(false);
    // 2.4 GB of float RGB, past every device's 2 GiB binding; then a row
    // wider than 65,535 workgroups of 16.
    for (width, height) in [(20_000, 10_000), (2_000_000, 2)] {
        let image = Rendered {
            width,
            height,
            pixels: Vec::new(),
        };
        let finished =
            (p.backend()).finish(&image, &Recipe::default(), 1., 0, Cancel::new(&cancel));
        assert!(finished.is_none());
        assert!(
            p.gpu().is_some(),
            "{width} × {height}: {:?}",
            p.fallback_reason()
        );
    }
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn a_region_beyond_the_gpu_limits_renders_on_the_cpu_and_keeps_the_gpu() {
    use crate::{
        camera_data::{CameraImage, Metadata},
        develop::{
            PreviewRenderer,
            pipeline::{Samples, pixel_params::PixelParams},
        },
    };
    let mut p = PreviewRenderer::with_gpu(&Default::default());
    assert!(p.gpu().is_some(), "{:?}", p.fallback_reason());
    let cancel = AtomicBool::new(false);
    let params = PixelParams::with(&[]);
    // Over the develop memory budget, then over the device's buffer limits; their
    // size alone, as the region is refused before its pixels are read.
    for edge in [5_000, 40_000] {
        let samples = std::sync::Arc::new(Samples {
            width: edge,
            height: edge,
            pixels: Vec::new(),
            positions: Vec::new(),
        });
        assert!(
            p.backend()
                .develop(&samples, &params, Cancel::new(&cancel))
                .is_none()
        );
        assert!(p.gpu().is_some(), "{edge}: {:?}", p.fallback_reason());
    }
    // The next, smaller render still uses the GPU (finishing, at full size).
    let (width, height) = (400, 300);
    let image = CameraImage {
        recovered: Default::default(),
        width,
        height,
        pixels: (0..width * height)
            .map(|i| [0.2 + (i % 7) as f32 * 0.01, 0.2, 0.1])
            .collect(),
        metadata: Metadata {
            width,
            height,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    p.render(&image, &Recipe::default(), 0, None, Cancel::new(&cancel))
        .unwrap();
    assert!(p.used_gpu());
}

/// The GPU per-pixel stage against the CPU reference, over recipes that exercise every
/// table and branch of `develop.wgsl`.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn gpu_develop_matches_cpu_pixel_stage() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
    };
    use std::sync::Arc;
    let metadata = Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        width: 64,
        height: 48,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let wave = |i: usize, k: f32| ((i as f32 * k).sin() * 0.5 + 0.5).powi(2);
    let image = Arc::new(CameraImage {
        width: 64,
        height: 48,
        pixels: (0..64 * 48)
            .map(|i| [wave(i, 0.37) * 1.3, wave(i, 0.21), wave(i, 0.13) * 1.1])
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    // The same with its darkest level lifted to about 2^-6, where Camera Raw's default
    // black adapts to it (`GlobalTone`'s default black).
    let lifted = Arc::new(CameraImage {
        pixels: image
            .pixels
            .iter()
            .map(|p| p.map(|v| 0.02 + 0.9 * v))
            .collect(),
        ..(*image).clone()
    });
    let n = 4000;
    let samples = Arc::new(Samples {
        width: 80,
        height: 50,
        // Dark, mid, bright and out-of-range camera values in all hue directions.
        pixels: (0..n)
            .map(|i| {
                [
                    wave(i, 0.71) * 1.6,
                    wave(i, 0.53) * 1.2,
                    wave(i, 0.29) * 1.5,
                ]
            })
            .collect(),
        positions: (0..n)
            .map(|i| {
                if i % 97 == 0 {
                    [f32::NAN; 2]
                } else {
                    [(i % 64) as f32, (i / 64 % 48) as f32]
                }
            })
            .collect(),
    });
    let plain = CameraProfile::camera_matrix_default(&metadata).unwrap();
    let tables = plain.clone().with_test_tables();
    // Converted negatives' tables are neutral at zero saturation, as a real profile's
    // are: a print takes colours above white to neutral white, whose float noise
    // otherwise reads a hue, and with it another cell, on each side.
    let neutral_tables = plain.clone().with_neutral_test_tables();
    let base = |profile: &CameraProfile| Recipe {
        profile: Some(Arc::new(profile.clone())),
        temperature: 5000.,
        ..Default::default()
    };
    let mut recipes = vec![base(&plain), base(&tables)];
    // A look's channel curves: red lifted, blue ending below white, green unchanged.
    recipes.push(base(&tables.clone().with_test_look_channels([
        &[[0., 0.12], [0.5, 0.59], [1., 1.]],
        &[[0., 0.], [1., 1.]],
        &[[0., 0.], [0.5, 0.43], [1., 0.9]],
    ])));
    // A look's RGB tables: 3D and 1D, clipping and extending the gamut.
    let rgb_tables = tables.clone().with_test_rgb_tables();
    recipes.extend(rgb_tables.iter().map(base));
    let mut r = base(&rgb_tables[0]);
    r.saturation = 0.3;
    r.grading[1] = [0.1, 0.3, 0.];
    recipes.push(r);
    // Over 100% a clipping table clips its blend to 0–1, which Color Grading's
    // ProPhoto gains would otherwise carry into the other channels.
    let mut r = base(&rgb_tables[3]);
    r.grading[1] = [0.1, 0.3, 0.];
    recipes.push(r);
    // Strong S master point curve across Refine Saturation 0, 50 and 100 (exercises both
    // C1-smooth endpoint clamping and per-channel Photoshop-luma Refine Saturation).
    for refine in [0., 0.5, 1.] {
        let mut s = base(&tables);
        s.curve.points = vec![
            [0., 0.],
            [64. / 255., 28. / 255.],
            [128. / 255., 128. / 255.],
            [192. / 255., 228. / 255.],
            [1., 1.],
        ];
        s.curve_saturation = refine;
        recipes.push(s);
    }
    let mut r = base(&tables);
    r.exposure = 0.7;
    r.contrast = 0.4;
    r.whites = -0.3;
    r.blacks = 0.2;
    r.effects.dehaze = 0.25;
    r.curve.insert([0.3, 0.25]);
    r.effects.channels[2].insert([0.6, 0.7]);
    r.effects.parametric = [0.2, -0.1, 0.3, 0.];
    r.curve_saturation = 0.4;
    r.black_point = 0.02;
    r.white_point = 0.97;
    r.midtone = 1.2;
    // Positive and negative Dehaze share the photo's haze model.
    let toned = recipes.len();
    recipes.push(r.clone());
    let mut negative = r.clone();
    negative.effects.dehaze = -0.5;
    recipes.push(negative);
    // #600: darkened highlights with maximum Dehaze must transform the haze's
    // airlight by the same per-pixel gain on both backends.
    let mut dehaze_highlights = r.clone();
    dehaze_highlights.effects.dehaze = 1.;
    dehaze_highlights.highlights = -1.;
    recipes.push(dehaze_highlights.clone());
    // #606 supplies a separate Clarity guide; Dehaze still needs the resulting gain.
    dehaze_highlights.effects.clarity = 0.7;
    recipes.push(dehaze_highlights);
    // The measured parametric curve, with moved splits, from here on.
    r.effects.parametric = [0.3, 0.2, -0.3, -0.2];
    r.effects.splits = [0.2, 0.45, 0.8];
    r.shadows = 0.5;
    r.highlights = -0.6;
    recipes.push(r.clone());
    r.hsl[1] = [0.3, -0.5, 0.4];
    r.hsl[5] = [-0.2, 0.6, -0.3];
    r.saturation = 0.2;
    r.vibrance = -0.3;
    r.grading[0] = [0.6, 0.4, -0.2];
    r.effects.global_grade = [0.1, 0.2, 0.1];
    r.effects.calibration = [[0.3, -0.2], [-0.4, 0.5], [0.2, 0.1]];
    r.effects.shadow_tint = -0.4;
    recipes.push(r.clone());
    // Grading at other Blending and Balance.
    let mut measured = r.clone();
    measured.grading[2] = [0.1, 0.5, 0.2];
    measured.effects.blending = 0.8;
    measured.effects.balance = -0.3;
    recipes.push(measured.clone());
    // Out-of-gamut colors clipped per channel.
    measured.saturation = 0.8;
    recipes.push(measured.clone());
    // Calibration measured on Camera Raw, between its measured slider positions.
    measured.effects.calibration = [[0.3, -0.75], [-0.4, 0.5], [0.9, 0.1]];
    recipes.push(measured.clone());
    // Saturation fading to gray below −50, with and without band sliders.
    measured.saturation = -0.7;
    recipes.push(measured.clone());
    measured.hsl = [[0.; 3]; 8];
    measured.vibrance = 0.;
    measured.saturation = -1.;
    recipes.push(measured.clone());
    // RAW SDR Vibrance across positive and negative extremes, with and without Saturation.
    measured.saturation = 0.;
    measured.vibrance = 1.;
    recipes.push(measured.clone());
    measured.vibrance = -1.;
    recipes.push(measured.clone());
    measured.saturation = -0.5;
    measured.vibrance = 0.5;
    recipes.push(measured.clone());
    // RAW SDR pre-tone-curve HSL: negative Green Saturation only (no PosSat/Lum tables),
    // pure Hue rotation, and multi-band Edit A / Edit B combinations with Vibrance & Saturation.
    measured.saturation = 0.;
    measured.vibrance = 0.;
    measured.hsl = [[0.; 3]; 8];
    measured.hsl[3][1] = -0.74;
    recipes.push(measured.clone());
    measured.hsl[3] = [0.65, 0., 0.];
    recipes.push(measured.clone());
    measured.hsl = [
        [0., -0.59, 0.],
        [0., 0.31, 0.],
        [0., 0.36, 0.],
        [0., -0.74, 0.],
        [0., 0.25, -0.09],
        [-0.07, 0.04, -0.30],
        [0., 0., 0.],
        [0., 0., 0.],
    ];
    measured.vibrance = 0.22;
    measured.saturation = 0.07;
    recipes.push(measured.clone());
    measured.hsl = [
        [0., 0., 0.],
        [0., 0., 0.],
        [0., 0.20, 0.],
        [0.18, -0.63, 0.45],
        [-0.04, 0.03, 0.],
        [-0.09, -0.11, -0.55],
        [0.35, 0.80, 0.60],
        [-0.50, -0.40, 0.25],
    ];
    recipes.push(measured);
    // Black & white from the chart tables, with a mix between measured positions.
    let mut mono = r.clone();
    mono.effects.monochrome = true;
    mono.effects.gray_mix = [0.3, -0.7, 0.1, 0., -0.2, 0.9, 0., -1.];
    recipes.push(mono.clone());
    // Color grading tones the black & white gray (#1187).
    mono.grading = [[0.58, 0.4, 0.2], [0.08, 0.3, -0.3], [0.11, 0.6, 0.5]];
    mono.effects.global_grade = [0.6, 0.25, -0.2];
    recipes.push(mono);
    // Point Color: overlapping swatches, one across red, with Variance and Range.
    let mut warm = crate::model::point_color::PointColor::sampled([0.6, 0.5, 0.2]);
    warm.shift = [0.4, -0.5, 0.3];
    warm.variance = 0.6;
    warm.range = 0.8;
    let mut red = crate::model::point_color::PointColor::sampled([5.8, 0.4, 0.1]);
    red.shift = [-0.6, 0.7, -0.4];
    red.range = 0.2;
    let mut cool = crate::model::point_color::PointColor::sampled([3.5, 0.3, 0.3]);
    cool.shift = [0.2, 0.3, 0.];
    cool.variance = -0.8;
    r.point_colors = vec![warm, red, cool];
    let point_colors = recipes.len();
    recipes.push(r.clone());
    // Visualize Range of the second swatch.
    let mut visualized = r.clone();
    visualized.point_colors =
        crate::model::point_color::visualize_range(&r.point_colors, 1).unwrap();
    recipes.push(visualized);
    r.effects.defringe = [0.5, 0.3];
    recipes.push(r.clone());
    r.effects.monochrome = true;
    r.effects.gray_mix = [0.2, -0.3, 0.1, 0.4, -0.2, 0.3, 0., -0.1];
    recipes.push(r);
    // SDR RAW (Auto default black) L255 scalar gain paths: negative Whites + positive
    // Blacks above +25, positive Whites overshoot + positive Blacks above +25, and negative
    // Exposure + positive Whites.
    recipes.push(Recipe {
        whites: -0.6,
        blacks: 0.6,
        ..base(&plain)
    });
    recipes.push(Recipe {
        whites: 0.8,
        blacks: 0.8,
        ..base(&plain)
    });
    recipes.push(Recipe {
        exposure: -1.5,
        whites: 1.0,
        ..base(&plain)
    });
    // SDR RAW with DefaultBlackRender::None (`!black_point && !rendered`): L255 scalar
    // gains apply to negative Whites and all positive Blacks (> 0, including <= +25).
    let none_raw = CameraProfile::embedded(&metadata);
    recipes.push(Recipe {
        whites: -0.6,
        blacks: 0.6,
        ..base(&none_raw)
    });
    recipes.push(Recipe {
        whites: 0.8,
        blacks: 0.2,
        ..base(&none_raw)
    });
    // A scanned negative's conversion, colour and black & white, with the controls
    // that read the converted photo.
    {
        use crate::model::negative::{FilmType, NegativeConversion};
        let colour = NegativeConversion {
            base: [1.4, 0.9, 1.2],
            dmin: [0.1, 0.15, 0.2],
            dmax: [1.6, 1.3, 1.5],
            ..NegativeConversion::new(FilmType::Colour)
        };
        let mut r = Recipe {
            negative: Some(colour.clone()),
            exposure: 0.3,
            contrast: 0.4,
            shadows: 0.3,
            ..base(&neutral_tables)
        };
        r.effects.dehaze = 0.2;
        recipes.push(r);
        // Whites and Blacks on a print's white curve, after its shoulder.
        recipes.push(Recipe {
            negative: Some(colour.clone()),
            whites: -0.4,
            blacks: 0.3,
            ..base(&neutral_tables)
        });
        // With HDR on: the master refuses a conversion, so the edit renders as its
        // SDR rendition, the print.
        let mut hdr = Recipe {
            negative: Some(colour.clone()),
            ..base(&neutral_tables)
        };
        hdr.hdr.enabled = true;
        assert!(crate::model::hdr::check_recipe(&hdr).is_err());
        recipes.push(hdr.resolved(&metadata).into_owned());
        recipes.push(Recipe {
            negative: Some(colour.with_film(FilmType::BlackWhite)),
            ..base(&plain)
        });
        // No base picked: the black point at the thin end, above the scan's white.
        recipes.push(Recipe {
            negative: Some(NegativeConversion {
                dmin: [0.3, 0.35, 0.4],
                dmax: [1.6, 1.5, 1.7],
                ..NegativeConversion::new(FilmType::Colour)
            }),
            ..base(&plain)
        });
        // Valid extreme channel range whose dark pixels hit the exponent clamp.
        recipes.push(Recipe {
            negative: Some(NegativeConversion {
                decode: Default::default(),
                film: FilmType::Colour,
                base: [1.; 3],
                dmin: [0.; 3],
                dmax: [0.05, 5., 5.],
            }),
            ..base(&plain)
        });
    }
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    // The swatches select part of the test image (the same source for both).
    let source = Source::new(&image);
    let without = develop_samples(
        source,
        &recipes[point_colors - 1],
        &samples,
        Cancel::new(&cancel),
        None,
    )?;
    let with = develop_samples(
        source,
        &recipes[point_colors],
        &samples,
        Cancel::new(&cancel),
        None,
    )?;
    let changed = (with.pixels.iter().zip(&without.pixels))
        .filter(|(a, b)| (0..3).any(|c| (a[c] - b[c]).abs() > 0.01))
        .count();
    assert!(changed > with.pixels.len() / 50, "{changed} pixels changed");
    // As a scan, the lifted image is a dim negative: its densest film still lets through
    // 0.02, so with `dmax` at 1.92 its brightest stays below the print's lift target and
    // the print lifts its upper tones. The conversions above all reach past white, so
    // their prints have no lift.
    let dim = Recipe {
        negative: Some(crate::model::negative::NegativeConversion {
            decode: Default::default(),
            film: crate::model::negative::FilmType::Colour,
            base: [1.25; 3],
            dmin: [0.05; 3],
            dmax: [1.92; 3],
        }),
        ..base(&plain)
    };
    let lifted_recipes = [recipes[1].clone(), recipes[toned].clone(), dim];
    // A rendered file (its pseudo-scene, as `photo::open_source` gives it): its 8-bit
    // levels and colors as its own samples, and the wide samples above, at its
    // defaults, with Whites and Blacks, and edited as a photo is.
    let srgb: Vec<[u8; 3]> = (0..=255u8)
        .map(|v| [v; 3])
        .chain((0..256).map(|i| {
            let w = |k: f32| (wave(i, k) * 255.).round() as u8;
            [w(0.71), w(0.53), w(0.29)]
        }))
        .collect();
    let rendered = Arc::new(crate::develop::pipeline::rendered_fixture(&srgb));
    let rendered_samples = Arc::new(Samples {
        width: srgb.len() as u32,
        height: 1,
        pixels: rendered.pixels.to_vec(),
        positions: (0..srgb.len()).map(|i| [i as f32, 0.]).collect(),
    });
    let untouched = Recipe::for_rendered(&rendered.metadata);
    let scanned = crate::model::negative::NegativeConversion {
        base: [0.85, 0.6, 0.4],
        dmin: [0.05, 0.08, 0.1],
        dmax: [1.7, 1.5, 1.6],
        ..crate::model::negative::NegativeConversion::new(crate::model::negative::FilmType::Colour)
    };
    let rendered_recipes = [
        untouched.clone(),
        Recipe {
            whites: 0.5,
            ..untouched.clone()
        },
        Recipe {
            blacks: -0.5,
            ..untouched.clone()
        },
        Recipe {
            whites: -0.4,
            blacks: 0.3,
            exposure: 0.5,
            ..untouched.clone()
        },
        {
            let mut r = Recipe {
                exposure: 1.,
                whites: 0.3,
                contrast: 0.5,
                incremental_temperature: 25.,
                ..untouched.clone()
            };
            r.update_wb(&rendered.metadata);
            r
        },
        // The cool-magenta 16× transition (`clip[2] = 0.375`, blue attenuated but
        // positive) and the deep cool-magenta corner (`clip[2] = 0.375`, where the
        // 16×-capped matrix takes grey blue below 0 into `scene_tone::rgb_tone`).
        Recipe {
            incremental_temperature: -25.,
            incremental_tint: 100.,
            ..untouched.clone()
        },
        Recipe {
            incremental_temperature: -75.,
            incremental_tint: 75.,
            ..untouched.clone()
        },
        // A rendered scan of a negative: its conversion reads the file's linear
        // values, which the port renders from the pseudo-scene it samples. Colour
        // film, colour film edited as a photo is, and black & white film.
        Recipe {
            negative: Some(scanned.clone()),
            ..untouched.clone()
        },
        {
            let mut r = Recipe {
                negative: Some(scanned.clone()),
                exposure: 0.4,
                contrast: 0.3,
                whites: -0.3,
                shadows: 0.4,
                incremental_temperature: 20.,
                ..untouched.clone()
            };
            r.update_wb(&rendered.metadata);
            r
        },
        Recipe {
            negative: Some(scanned.with_film(crate::model::negative::FilmType::BlackWhite)),
            ..untouched
        },
    ];
    let cases = (recipes.iter().map(|r| (&image, r, &samples)))
        .chain(lifted_recipes.iter().map(|r| (&lifted, r, &samples)))
        .chain(
            rendered_recipes
                .iter()
                .flat_map(|r| [(&rendered, r, &rendered_samples), (&rendered, r, &samples)]),
        );
    // Converted negatives whose print rolls highlights off above white, and those whose
    // print lifts a dim frame's upper tones.
    let (mut shoulders, mut lifts) = (0, 0);
    for (i, (image, recipe, samples)) in cases.enumerate() {
        let source = Source::new(image);
        let params = pixel_params(source, recipe).expect("GPU port covers this recipe");
        if recipe.negative.is_some() {
            let print = params.get(crate::develop::pipeline::pixel_params::slot::SCENE_PRINT);
            shoulders += (print[5] > 0.) as usize;
            lifts += (print[3] > 0.) as usize;
        }
        let expected = develop_samples(source, recipe, samples, Cancel::new(&cancel), None)?;
        let actual = gpu.develop(samples, &params, Cancel::new(&cancel))?;
        // At a rendered file's defaults the GPU reproduces the file, as the CPU does.
        if std::ptr::eq(samples, &rendered_samples) && std::ptr::eq(recipe, &rendered_recipes[0]) {
            let off = |pixels: &[[f32; 3]]| -> Vec<_> {
                (pixels.iter().zip(&srgb))
                    .filter(|(got, want)| {
                        (0..3).any(|c| (got[c] * 255. - want[c] as f32).abs() > 1.)
                    })
                    .map(|(got, want)| (*want, got.map(|v| v * 255.)))
                    .collect()
            };
            let (cpu, gpu) = (off(&expected.pixels), off(&actual.pixels));
            assert!(
                cpu.is_empty() && gpu.is_empty(),
                "recipe {i}: CPU {cpu:?}, GPU {gpu:?}"
            );
        }
        // A converted rendered scan's levels render from the print's paper black to
        // white, so the comparison below is of a picture, not of a clipped frame.
        if std::ptr::eq(samples, &rendered_samples) && recipe.negative.is_some() {
            let greys = expected.pixels[..256].iter().map(|p| p[1]);
            let (lo, hi) = greys.fold((1f32, 0f32), |(lo, hi), v| (lo.min(v), hi.max(v)));
            assert!(lo < 0.1 && hi > 0.9, "recipe {i}: greys {lo} to {hi}");
            let distinct = (expected.pixels[..256].windows(2))
                .filter(|w| (w[0][1] - w[1][1]).abs() > 1e-4)
                .count();
            assert!(distinct > 100, "recipe {i}: {distinct} distinct grey steps");
        }
        let d: Vec<f32> = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .collect();
        let mean = d.iter().sum::<f32>() / d.len() as f32;
        let mut sorted = d;
        sorted.sort_by(f32::total_cmp);
        let (p999, max) = (sorted[sorted.len() * 999 / 1000], sorted[sorted.len() - 1]);
        eprintln!("recipe {i}: max {max:.6}, 99.9% {p999:.6}, mean {mean:.8}");
        // Near-neutral pixels have an unstable Oklab/ProPhoto hue angle after the
        // sRGB↔Oklab round-trip (`d ~ 1e-7`), which can pick a different `s = 0` hue
        // cell of `black_white_chart.bin` (2^-0.00075 = 0.99948 vs 2^+0.00025 = 1.00017,
        // a 0.00030 / 0.08-code-value step at white). Previously, post-curve Saturation/
        // Vibrance in `ColorMixer` shifted clipped white slightly off [1, 1, 1]; with
        // RAW SDR Saturation/Vibrance running before `ProfileToneCurve`, ~15% of test
        // samples enter `black_white_stage` at exact [1, 1, 1] and hit this ~0.00030
        // CPU-vs-Metal FMA rounding step (mean ~4.6e-5); every non-monochrome recipe
        // stays below 2e-5 (actual <= 1.5e-6).
        let mean_limit = if recipe.effects.monochrome {
            6e-5
        } else {
            2e-5
        };
        assert!(
            p999 < 1e-3 && max < 0.02 && mean < mean_limit,
            "recipe {i}: max {max}, 99.9% {p999}, mean {mean}"
        );
    }
    assert!(shoulders >= 2, "{shoulders} prints with a shoulder");
    assert!(lifts >= 1, "{lifts} prints with an upper lift");
    Ok(())
}

/// Reads a presented texture back as RGB bytes.
fn read_texture(gpu: &Processor, texture: &wgpu::Texture) -> Result<Vec<u8>> {
    let row = (texture.width() * 4).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: row as u64 * texture.height() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    let bytes = buffer.slice(..).get_mapped_range()?;
    Ok(bytes
        .chunks_exact(row as usize)
        .flat_map(|r| r[..texture.width() as usize * 4].as_chunks::<4>().0.iter())
        .flat_map(|p| [p[0], p[1], p[2]])
        .collect())
}

/// Previews presented on the GPU (develop, sharpening, spatial effects, clipping
/// overlay, histogram) against the CPU renderer's pixels, for Fit, full size and a
/// 100% region.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn presented_previews_match_the_cpu_render() -> Result<()> {
    check_presented_previews(157, 103, false)?;
    // Exact half-size CA sampling, without the geometry/spatial-effects stack.
    check_presented_previews(156, 104, true)
}

#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn check_presented_previews(w: u32, h: u32, ca_only: bool) -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
    };
    use std::sync::Arc;
    let radial = |values: Vec<f32>| crate::optics::Radial {
        knots: (0..values.len())
            .map(|i| i as f32 / (values.len() - 1) as f32)
            .collect(),
        values,
    };
    let metadata = Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        xtrans: true,
        width: w,
        height: h,
        lens: Some(crate::optics::LensCorrection {
            vignetting: Some(radial(vec![1., 1.1, 1.3, 1.6])),
            distortion: Some(radial(vec![1., 0.99, 1.02, 1.05])),
            chromatic: Some([
                radial(vec![1., 1.001, 1.002]),
                radial(vec![1., 0.999, 0.998]),
            ]),
            gain_map: Some(crate::optics::GainGrid {
                // Before the warp: each channel reads it where the built-in
                // aberration has it sample.
                area: [0.05, 0.1, 0.95, 0.9],
                after_warp: false,
                points: [3, 4],
                origin: [0., 0.],
                spacing: [0.5, 1. / 3.],
                planes: 3,
                gains: (0..12)
                    .flat_map(|i| [1. + i as f32 * 0.05, 1.1, 1.3 - i as f32 * 0.02])
                    .collect(),
            }),
            // Off the image centre, as Nikon's and DNG opcodes' centres are. This image's
            // three-pixel stripes, with color noise reduction and sharpening, turn the
            // GPU's rounding of sample positions (a few ulps, 4e-5 px at x = 144) into
            // up to 7 levels at single pixels for some centres left of the middle (0.46,
            // 0.47), where the samples themselves agree within 2e-5.
            centre: [0.53, 0.47],
            ..Default::default()
        }),
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    // Remove Chromatic Aberration's measurement, as if made from the photo.
    let _ = metadata.lateral_ca.set(Some([
        radial(vec![1., 1.002, 1.004]),
        radial(vec![1., 0.998, 0.997]),
    ]));
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                // A finite constant-color strip exercises one-sided coherence
                // at its boundary, alongside the varied surrounding texture.
                if (32..68).contains(&(i / w)) {
                    let period = if ca_only && y >= 50. { 3.8 } else { 3.03 };
                    let phase = if ca_only {
                        std::f32::consts::FRAC_PI_4
                    } else {
                        0.
                    };
                    let v = 0.1 + 0.06 * (std::f32::consts::TAU * x / period + phase).sin();
                    return [1.08 * v, v, 0.92 * v];
                }
                // Fine stripes exercise the CPU/GPU CA chromaticity safeguard too.
                let v = 0.3
                    + 0.15 * (x * 0.21).sin() * (y * 0.13).cos()
                    + 0.08 * (x * 0.9).sin()
                    + 0.06 * (std::f32::consts::TAU * x / 3.03).sin();
                [v * 1.3, v, v * 0.8 + x / w as f32 * 0.3]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = CameraProfile::camera_matrix_default(&metadata)
        .unwrap()
        .with_test_tables();
    let base = Recipe {
        profile: Some(Arc::new(profile)),
        temperature: 5000.,
        exposure: 0.4,
        shadows: 0.3,
        sharpening: 0.8,
        sharpening_radius: 1.2,
        sharpening_masking: 0.3,
        ..Default::default()
    };
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    let mut cpu = PreviewRenderer::default();
    let cancel = AtomicBool::new(false);
    // `ca`: 1 the measured aberration alone, 2 with the built-in distortion. Each
    // spatial run has another vignette style and amount.
    use crate::model::effects::VignetteStyle::*;
    use crate::rendered::ClipOverlay;
    let (none, both) = (
        ClipOverlay::NONE,
        ClipOverlay {
            shadows: true,
            highlights: true,
        },
    );
    let shadows = ClipOverlay {
        shadows: true,
        ..none
    };
    let highlights = ClipOverlay {
        highlights: true,
        ..none
    };
    // Manual Vignetting is sampled with the lens profile's; `lens_alone` without lens
    // data, where the manual gain alone makes the lens stage.
    for (spatial, clipping, ca, (style, vignette), lens_alone) in [
        (false, shadows, 0, (HighlightPriority, 0.), false),
        (false, none, 1, (HighlightPriority, 0.), false),
        (true, none, 0, (HighlightPriority, -0.3), false),
        (true, both, 0, (ColorPriority, -0.6), false),
        (true, highlights, 0, (PaintOverlay, -0.5), false),
        (true, none, 1, (HighlightPriority, 0.5), false),
        (true, none, 2, (ColorPriority, 0.4), false),
        (true, none, 0, (PaintOverlay, 0.7), false),
        (true, none, 0, (ColorPriority, 0.), true),
    ] {
        if ca_only != (!spatial && ca == 1) {
            continue;
        }
        let mut recipe = base.clone();
        if spatial {
            recipe.effects.grain = 0.4;
            recipe.effects.vignette = vignette;
            recipe.effects.vignette_style = style;
            recipe.effects.vignette_highlights = 0.6;
            recipe.effects.vignette_roundness = -0.3;
            recipe.effects.vignette_midpoint = 0.4;
            recipe.effects.lens_vignette = 0.2;
            recipe.effects.clarity = 0.3;
            recipe.effects.texture = -0.4;
            recipe.whites = 0.6;
            // Geometry and lens correction sample the denoised camera image.
            recipe.straighten = 3.;
            recipe.crop = [0.05, 0.1, 0.95, 0.92];
            recipe.transform.vertical = 0.2;
            recipe.upright.mode = crate::model::transform::UprightMode::Level;
            recipe.upright.corrections = vec![[1., 0., 0., 0., 1., 0., 0., 0., 1.]; 4];
            recipe.upright.corrections[3] = [1.02, 0.01, -0.02, -0.02, 1.02, 0.01, 0.01, 0., 1.];
            recipe.lens_builtin = true;
            recipe.lens_distortion = 0.8;
            recipe.lens_manual_distortion = 0.3;
            recipe.noise_luma = 0.4;
            recipe.noise_chroma = 0.5;
        }
        if ca > 0 {
            recipe.lens_builtin = ca == 2;
            recipe.lens_ca = true;
        }
        if lens_alone {
            recipe.lens_builtin = false;
            recipe.effects.lens_vignette = -0.6;
        }
        for (max_edge, region) in [
            (78, None),
            (60, None),
            (0, None),
            (0, Some([10, 7, 50, 40])),
        ] {
            if max_edge == 78 && !ca_only {
                continue;
            }
            let display = super::Display {
                slot: if region.is_some() {
                    super::Slot::Region
                } else {
                    super::Slot::Whole
                },
                clipping,
                monitor: None,
                navigator: Some(20),
                thumbnail: Some(30),
                scope: Some(25),
                samples: true,
                pixels: true,
            };
            let Output::Pixels(expected, judged) = cpu.render_to(
                &image,
                &recipe,
                max_edge,
                region,
                Cancel::new(&cancel),
                None,
            )?
            else {
                panic!("the CPU renders pixels");
            };
            let Output::Frame(frame) = gpu.render_to(
                &image,
                &recipe,
                max_edge,
                region,
                Cancel::new(&cancel),
                Some(&display),
            )?
            else {
                panic!("{:?}", gpu.fallback_reason());
            };
            assert_eq!(
                (frame.width, frame.height),
                (expected.width, expected.height)
            );
            let mut rgb = expected.rgb8();
            clipping.paint(&mut rgb, &judged);
            let processor = gpu.gpu().unwrap();
            // The photo stayed on the device: sampled there, not on the CPU.
            assert!(!processor.resident.as_ref().unwrap().samples.is_empty());
            let mut actual = read_texture(processor, frame.texture.texture())?;
            // The frame read back as RGBA is the texture, opaque, row by row
            // whatever the copy's row padding (none of these widths is aligned).
            let (width, height, rgba) = frame.pixels.as_ref().expect("asked for");
            assert_eq!((*width, *height), (frame.width, frame.height));
            assert!(rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255));
            assert!(
                (rgba.as_chunks::<4>().0.iter().map(|p| [p[0], p[1], p[2]])).eq(actual
                    .as_chunks::<3>()
                    .0
                    .iter()
                    .copied())
            );
            // The warnings judge the GPU's own ProPhoto render in Melissa RGB, as the
            // CPU judges its own: a value within float rounding of a threshold may
            // land on either side of it, so a few pixels may differ by their warning
            // alone, and are then compared without it.
            let warning = |p: &[u8; 3]| {
                *p == crate::rendered::ClipOverlay::HIGHLIGHT_COLOR
                    || *p == crate::rendered::ClipOverlay::SHADOW_COLOR
            };
            let mut flipped = 0;
            for (a, e) in actual
                .as_chunks_mut::<3>()
                .0
                .iter_mut()
                .zip(rgb.as_chunks::<3>().0)
            {
                if a != e && (warning(a) || warning(e)) {
                    *a = *e;
                    flipped += 1;
                }
            }
            let shown = (frame.width * frame.height) as usize;
            assert!(flipped <= shown / 200 + 2, "{flipped} warnings differ");
            let worst = actual
                .iter()
                .zip(&rgb)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap();
            let label = format!(
                "{w}x{h} spatial={spatial} clipping={clipping:?} ca={ca} {style:?} {vignette} {max_edge} {region:?}"
            );
            let changed = actual.iter().zip(&rgb).filter(|(a, b)| a != b).count();
            eprintln!(
                "{label}: largest difference {worst}, {changed} of {} values",
                rgb.len()
            );
            // Inside this fixture's synthetic constant-color 3.03-pixel X-Trans stripe
            // strip, GPU Texture's 1/8192 EV (`i16`) quantization can round a boundary
            // pixel by 1 step (~2e-5), flipping `stripe_ca_sample`'s binary threshold on
            // an isolated pixel under `ca == 2` just like the `4e-5 px` sample rounding
            // noted on `centre` above. Keep strict `<= 1` everywhere else and bound
            // isolated `ca == 2` outliers tightly.
            let check_rgb_diff = |actual: &[u8], expected: &[u8], kind: &str| {
                let worst = actual
                    .iter()
                    .zip(expected)
                    .map(|(a, b)| a.abs_diff(*b))
                    .max()
                    .unwrap();
                if spatial && ca == 2 {
                    let over_one = actual
                        .iter()
                        .copied()
                        .zip(expected.iter().copied())
                        .filter(|&(a, b)| a.abs_diff(b) > 1)
                        .count();
                    assert!(
                        worst <= 4 && over_one <= 6,
                        "{label}: {kind} largest difference {worst} ({over_one} values > 1)"
                    );
                } else {
                    assert!(worst <= 1, "{label}: {kind} largest difference {worst}");
                }
            };
            check_rgb_diff(&actual, &rgb, "frame");
            // The photo's histogram is the whole photo's; a region's is never shown.
            let histogram = &*judged.histogram;
            if region.is_some() {
                assert_eq!(*frame.histogram, crate::rendered::Histogram::EMPTY);
            }
            // Counted in Melissa RGB from the GPU's own ProPhoto render, so within
            // its float rounding.
            let clipped =
                |h: &crate::rendered::Histogram| [h.clipped.shadows, h.clipped.highlights].concat();
            for (gpu, cpu) in clipped(&frame.histogram)
                .iter()
                .zip(clipped(histogram))
                .filter(|_| region.is_none())
            {
                assert!(
                    gpu.abs_diff(cpu) <= cpu / 100 + 2,
                    "{label}: clipped {gpu} vs {cpu}"
                );
            }
            for (gpu, cpu) in frame
                .histogram
                .bins
                .iter()
                .zip(&histogram.bins)
                .filter(|_| region.is_none())
            {
                let total: u32 = gpu.iter().sum();
                assert_eq!(
                    total,
                    cpu.iter().sum::<u32>(),
                    "{label}: the photo's pixels"
                );
                let moved: u32 = gpu.iter().zip(cpu).map(|(a, b)| a.abs_diff(*b)).sum();
                assert!(moved <= total / 50 + 2, "{label}: histogram moved {moved}");
            }
            let navigator = frame.navigator.as_ref().unwrap();
            let [nw, nh] = navigator.size();
            assert_eq!(nw.max(nh), 20);
            let (tw, th, bytes) = frame.thumbnail.as_ref().unwrap();
            assert_eq!(((*tw).max(*th), bytes.len()), (30, (tw * th * 3) as usize));
            // The vectorscope's copy is the plain photo reduced as the CPU reduces
            // its pixels (`quality::reduced`): from 8-bit values, so within a
            // level or two.
            let (vw, vh, scope) = frame.scope.as_ref().unwrap();
            let reduced = crate::develop::quality::reduced(&expected, 25);
            assert_eq!((*vw, *vh), (reduced.width, reduced.height), "{label}");
            let worst = scope
                .iter()
                .zip(reduced.rgb8())
                .map(|(a, b)| a.abs_diff(b))
                .max()
                .unwrap();
            assert!(worst <= 2, "{label}: vectorscope copy differs by {worst}");
            // The loupe's samples are the photo without the clipping overlay.
            let (sw, sh, samples) = frame.samples.as_ref().unwrap();
            assert_eq!((*sw, *sh), (frame.width, frame.height));
            let plain = expected.rgb8();
            check_rgb_diff(samples, &plain, "loupe samples");
        }
    }
    Ok(())
}

/// Panning at 100% renders regions of one size; each goes into a texture other than
/// the one the viewport draws, which would otherwise show it at the old position.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn panning_never_writes_the_drawn_region() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        develop::{PreviewRenderer, quality::Output},
    };
    let (w, h) = (120, 80);
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| [0.2 + (i % w) as f32 / w as f32 * 0.5, 0.3, 0.4])
            .collect(),
        metadata: Metadata {
            width: w,
            height: h,
            wb: [2., 1., 1.8],
            cam_xyz: [[1.1, -0.5, -0.1], [-0.4, 1.2, 0.2], [-0.1, 0.15, 0.5]],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let recipe = Recipe {
        profile: Some(std::sync::Arc::new(
            crate::camera_profiles::CameraProfile::camera_matrix_default(&image.metadata)
                .unwrap()
                .with_test_tables(),
        )),
        ..Default::default()
    };
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    let cancel = AtomicBool::new(false);
    let mut drawn: Option<TextureLease> = None;
    for x in [0, 4, 8, 12, 16] {
        let display = super::Display {
            slot: super::Slot::Region,
            clipping: crate::rendered::ClipOverlay::NONE,
            monitor: None,
            navigator: None,
            thumbnail: None,
            scope: None,
            samples: false,
            pixels: false,
        };
        let Output::Frame(frame) = gpu.render_to(
            &image,
            &recipe,
            0,
            Some([x, 10, 60, 40]),
            Cancel::new(&cancel),
            Some(&display),
        )?
        else {
            panic!("{:?}", gpu.fallback_reason());
        };
        if let Some(prev) = &drawn {
            assert_ne!(
                frame.texture.id(),
                prev.id(),
                "x={x}: wrote the leased drawn region"
            );
            assert!(prev.is_intact(), "x={x}: overwrote leased generation");
            let processor = gpu.gpu().unwrap();
            assert_eq!(
                processor.generation(prev.texture()),
                Some(prev.generation()),
                "x={x}"
            );
            assert!(prev.weak_id().is_alive(), "x={x}: dropped leased texture");
        }
        drawn = Some(frame.texture);
    }
    Ok(())
}

/// Masks on the GPU match the CPU reference: every slider the port renders, with
/// partial and overlapping weights.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn gpu_masks_match_cpu_pixel_stage() -> Result<()> {
    use crate::model::masks::LocalAdjust;
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{
            masks::MaskWeights,
            pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
        },
    };
    use std::sync::Arc;
    let metadata = Metadata {
        make: "Fujifilm".into(),
        model: "X100F".into(),
        width: 64,
        height: 48,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let wave = |i: usize, k: f32| ((i as f32 * k).sin() * 0.5 + 0.5).powi(2);
    let image = Arc::new(CameraImage {
        width: 64,
        height: 48,
        pixels: (0..64 * 48)
            .map(|i| [wave(i, 0.37) * 1.3, wave(i, 0.21), wave(i, 0.13) * 1.1])
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let n = 4000;
    let samples = Arc::new(Samples {
        width: 80,
        height: 50,
        pixels: (0..n)
            .map(|i| [wave(i, 0.71) * 1.4, wave(i, 0.53), wave(i, 0.29) * 1.2])
            .collect(),
        positions: (0..n)
            .map(|i| [(i % 64) as f32, (i / 64 % 48) as f32])
            .collect(),
    });
    let profile = CameraProfile::camera_matrix_default(&metadata).unwrap();
    let mut r = Recipe {
        profile: Some(Arc::new(profile)),
        temperature: 5000.,
        exposure: 0.3,
        contrast: 0.2,
        shadows: 0.2,
        ..Default::default()
    };
    // Active masks, as the weights' would be: what decides that the haze is measured.
    let shape = crate::model::masks::MaskComponent::new(crate::model::masks::MaskShape::Linear {
        from: [0.2, 0.5],
        to: [0.8, 0.5],
    });
    let group = crate::model::masks::MaskGroup {
        components: vec![shape],
        ..Default::default()
    };
    r.masks = vec![group.clone(), group];
    let adjust = [
        LocalAdjust {
            temperature: 0.4,
            tint: -0.3,
            exposure: 0.8,
            contrast: 0.5,
            whites: -0.4,
            blacks: 0.3,
            dehaze: 0.2,
            highlights: -0.5,
            shadows: 0.6,
            ..Default::default()
        },
        LocalAdjust {
            exposure: -0.6,
            hue: 40.,
            saturation: -0.4,
            color: [0.6, 0.5],
            ..Default::default()
        },
    ];
    let weights = MaskWeights::new(
        adjust.iter().map(|a| a.delta(0.9)).collect(),
        Arc::new(
            (0..n)
                .flat_map(|i| {
                    [
                        (i * 7 % 256) as u8,
                        if i % 3 == 0 { 0 } else { (i * 13 % 256) as u8 },
                    ]
                })
                .collect(),
        ),
    );
    for (m, a) in r.masks.iter_mut().zip(adjust) {
        m.adjust = a;
    }
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::from(image.as_ref());
    r.whites = 0.3;
    // The masks' Dehaze alone, added to a positive slider, and to a negative one where
    // the sum crosses zero: the photo's haze and the tables on either side.
    for dehaze in [0., 0.3, -0.1] {
        r.effects.dehaze = dehaze;
        let mut params = pixel_params(source, &r).expect("GPU port covers this recipe");
        assert!(params.set_masks(source, &r, Some(&weights)));
        let expected = develop_samples(source, &r, &samples, Cancel::new(&cancel), Some(&weights))?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let d: Vec<f32> = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .collect();
        let mean = d.iter().sum::<f32>() / d.len() as f32;
        let max = d.iter().copied().fold(0., f32::max);
        eprintln!("masks, Dehaze {dehaze}: max {max:.6}, mean {mean:.8}");
        assert!(
            max < 2e-3 && mean < 2e-5,
            "Dehaze {dehaze}: max {max}, mean {mean}"
        );
    }
    Ok(())
}

/// Every shader module, assembled as the device receives it, parses and validates
/// as WGSL, with the entry points the pipelines ask for. The hardware tests above are
/// ignored by default, so this is the check that runs in CI.
#[test]
fn shaders_are_valid_wgsl() {
    use wgpu::naga::{
        front::wgsl,
        valid::{Capabilities, ValidationFlags, Validator},
    };
    let prelude = crate::develop::pipeline::pixel_params::wgsl_prelude();
    // Every develop variant: each leaves out different code.
    let lean = super::develop::Variant {
        masks: false,
        local_curves: false,
        local_points: false,
        color: false,
        local: false,
        dehaze: false,
        hdr: false,
        output_space: crate::color::OutputSpace::Srgb,
        judged: false,
        linear_rec2020: false,
        kept_read: true,
        look: false,
        enh: false,
        enh_curve: false,
        raw_vibrance: false,
        raw_hsl: false,
        rendered_tone: false,
        tex_lut: false,
        tone_uniform: true,
        curves: false,
        clarity: false,
        vignette: false,
    };
    let dual = super::develop::Variant {
        judged: true,
        ..super::develop::Variant::FULL
    };
    let linear_rec2020 = super::develop::Variant {
        linear_rec2020: true,
        kept_read: true,
        tex_lut: true,
        ..super::develop::Variant::FULL
    };
    let modules: [(&str, String, &[&str]); 10] = [
        (
            "develop.wgsl",
            prelude.clone()
                + &super::develop::Variant::FULL.constants()
                + include_str!("develop.wgsl"),
            &["develop"],
        ),
        (
            "develop.wgsl, dual judged variant",
            prelude.clone() + &dual.constants() + include_str!("develop.wgsl"),
            &["develop"],
        ),
        (
            "develop.wgsl, linear Rec.2020 display filter variant",
            prelude.clone() + &linear_rec2020.constants() + include_str!("develop.wgsl"),
            &["develop"],
        ),
        (
            "develop.wgsl, lean variant",
            prelude.clone() + &lean.constants() + include_str!("develop.wgsl"),
            &["develop"],
        ),
        (
            "develop.wgsl, HDR variant",
            prelude + &super::develop::Variant::HDR.constants() + include_str!("develop.wgsl"),
            &["develop"],
        ),
        (
            "local.wgsl",
            super::sampling::wgsl_prelude() + include_str!("local.wgsl"),
            &["sample_region"],
        ),
        (
            "finish.wgsl",
            include_str!("finish.wgsl").into(),
            &[
                "blur_horizontal",
                "sharpen",
                "resize_vertical",
                "resize_horizontal",
            ],
        ),
        (
            "present.wgsl",
            include_str!("present.wgsl").into(),
            &[
                "blur_horizontal",
                "sharpen",
                "present",
                "judge_only",
                "spatial_only",
            ],
        ),
        (
            "reduce.wgsl",
            include_str!("reduce.wgsl").into(),
            &["reduce"],
        ),
        (
            "filter_bridge.wgsl",
            include_str!("filter_bridge.wgsl").into(),
            &[
                "rgb3_to_rgba4",
                "rgba4_to_rgb3",
                "downsample_rgba",
                "upsample_rgba",
                "extract_mask",
                "mask_auto_blend",
            ],
        ),
    ];
    for (name, source, entries) in modules {
        let module = wgsl::parse_str(&source)
            .unwrap_or_else(|e| panic!("{name}:\n{}", e.emit_to_string(&source)));
        // No optional feature is requested from the device (`Processor::new` and the
        // UI's device use the defaults), so the shaders must validate without any.
        Validator::new(ValidationFlags::all(), Capabilities::empty())
            .validate(&module)
            .unwrap_or_else(|e| panic!("{name}: {}", e.emit_to_string(&source)));
        let found: Vec<&str> = module
            .entry_points
            .iter()
            .map(|e| e.name.as_str())
            .collect();
        for entry in entries {
            assert!(
                found.contains(entry),
                "{name} has no entry point {entry}: {found:?}"
            );
        }
    }
}

/// `PreviewRenderer::judge_histogram` reduces the Melissa RGB histogram on the GPU
/// (with sharpening, vignette, and grain) and matches the CPU `judge()` reference.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_judge_histogram_matches_cpu() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::develop::PreviewRenderer;
    use std::sync::Arc;
    let (w, h) = (128u32, 96u32);
    let pixels: Vec<[f32; 3]> = (0..h)
        .flat_map(|y| {
            (0..w).map(move |x| {
                let u = x as f32 / w as f32;
                let v = y as f32 / h as f32;
                [0.02 + 0.9 * u, 0.04 + 0.8 * v, 0.03 + 0.7 * (1. - u * v)]
            })
        })
        .collect();
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.524],
        ],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&image.metadata)
        .unwrap()
        .with_test_tables();
    let mut recipe = Recipe {
        profile: Some(Arc::new(profile)),
        exposure: 0.35,
        contrast: 0.25,
        shadows: 0.3,
        highlights: -0.25,
        sharpening: 0.4,
        ..Recipe::default()
    };
    recipe.effects.vignette = -0.25;
    recipe.effects.grain = 0.2;
    let mut cpu = PreviewRenderer::default();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "expected hardware GPU adapter");
    for edge in [128, 80] {
        let expected = cpu.judge(&image, &recipe, edge, Cancel::NEVER)?.histogram;
        let display = super::Display {
            slot: super::Slot::Whole,
            clipping: crate::rendered::ClipOverlay::NONE,
            monitor: None,
            navigator: None,
            thumbnail: None,
            scope: None,
            samples: false,
            pixels: false,
        };
        let crate::develop::quality::Output::Frame(frame) =
            gpu.render_to(&image, &recipe, edge, None, Cancel::NEVER, Some(&display))?
        else {
            panic!("expected GPU frame at edge={edge}");
        };
        let actual = gpu.judge_histogram(&image, &recipe, edge, Cancel::NEVER)?;
        assert!(
            gpu.used_gpu(),
            "expected judge_histogram(edge={edge}) to run on GPU (fallback={:?})",
            gpu.fallback_reason()
        );
        assert_eq!(
            *actual, *frame.histogram,
            "edge={edge}: judge_histogram must match present's histogram exactly"
        );
        for (c, (g, e)) in actual.bins.iter().zip(&expected.bins).enumerate() {
            let total: u32 = g.iter().sum();
            assert_eq!(
                total,
                e.iter().sum::<u32>(),
                "edge={edge} channel {c} pixel count"
            );
            let moved: u32 = g.iter().zip(e).map(|(a, b)| a.abs_diff(*b)).sum();
            assert!(
                moved <= total / 50 + 2,
                "edge={edge} channel {c} histogram diverged: moved {moved} of {total}"
            );
        }
    }
    Ok(())
}
#[test]
fn previews_submit_only_once_the_window_surface_is_reconfigured() {
    let surface = reconfiguring_surface();
    let (tx, rx) = mpsc::channel();
    let preview = std::thread::spawn(move || maybe_submitting(true, || tx.send(()).unwrap()));
    assert!(rx.recv_timeout(Duration::from_millis(100)).is_err());
    drop(surface);
    rx.recv_timeout(Duration::from_secs(10)).unwrap();
    preview.join().unwrap();
}

#[test]
fn dedicated_device_submits_bypass_surface_reconfiguration_lock() {
    let _surface = reconfiguring_surface();
    let (tx, rx) = mpsc::channel();
    let dedicated = std::thread::spawn(move || maybe_submitting(false, || tx.send(()).unwrap()));
    // Must complete immediately while the window surface write lock is held.
    rx.recv_timeout(Duration::from_secs(2))
        .expect("dedicated device submission must not block on SURFACE lock");
    dedicated.join().unwrap();
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn processor_shared_with_surface_flag_and_lease_reclaim_on_hardware() -> Result<()> {
    let options = Options::default();
    let dedicated = Processor::new(&options)?;
    assert!(!dedicated.is_shared_with_surface());

    let (device, queue, info) = open(&options, "shared-flag test")?;
    let shared = Processor::with_device(device, queue, &info)?;
    assert!(shared.is_shared_with_surface());

    // Dedicated processor completes a GPU submission even while `reconfiguring_surface()`
    // is held on another thread.
    let _surface = reconfiguring_surface();
    let encoder = dedicated.device.create_command_encoder(&Default::default());
    let sub = submit_on(&dedicated.queue, encoder, dedicated.shared_with_surface);
    wait_on(&dedicated.device, sub, dedicated.shared_with_surface)?;
    drop(_surface);
    Ok(())
}

/// The device lets go of a photo that was left even when the next render uploads
/// nothing: one with no display, as the whole photo's histogram at 100% is rendered,
/// takes the CPU path, and the photo before it stayed on the device, its image and
/// every cached stage keyed by it alive.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn the_device_lets_go_of_a_photo_left_when_the_next_render_uploads_none() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
    };
    use std::sync::Arc;
    let (w, h) = (157, 103);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let photo = |gain: f32| CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let v = gain * (0.2 + 0.25 * (x * 0.17).sin() * (y * 0.11).cos());
                [v * 1.3, v, v * 0.8]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = CameraProfile::camera_matrix_default(&metadata)
        .unwrap()
        .with_test_tables();
    let recipe = Recipe {
        profile: Some(Arc::new(profile)),
        contrast: 0.3,
        ..Default::default()
    };
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let cancel = AtomicBool::new(false);
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    let first = photo(1.);
    let Output::Frame(_) = renderer.render_to(
        &first,
        &recipe,
        90,
        None,
        Cancel::new(&cancel),
        Some(&display),
    )?
    else {
        panic!("{:?}", renderer.fallback_reason());
    };
    // The photo's level is on the device while it is the photo shown.
    let on_device = |renderer: &PreviewRenderer| {
        let resident = renderer.gpu().unwrap().resident.as_ref().unwrap();
        (resident.photo.is_some(), resident.samples.len())
    };
    assert_eq!(on_device(&renderer), (true, 1));
    let left = Arc::downgrade(first.recovered.get().unwrap());
    drop(first);
    // The next photo, rendered with no display: nothing is uploaded.
    let second = photo(0.7);
    renderer.render(&second, &recipe, 90, None, Cancel::new(&cancel))?;
    assert_eq!(on_device(&renderer), (false, 0));
    assert_eq!(left.strong_count(), 0, "the photo left is still held");
    Ok(())
}

/// While the Basic sliders move, the Contrast pivot and the Shadows/Highlights map's
/// base are kept with the photo's measures, the map's grids on the device, and the
/// develop pass keeps its camera color: every frame is the one a renderer that
/// measures and builds everything again presents.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn kept_stages_present_the_frames_of_a_fresh_renderer() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
    };
    use std::sync::Arc;
    let (w, h) = (157, 103);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let image = Arc::new(CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let v = 0.2 + 0.25 * (x * 0.17).sin() * (y * 0.11).cos() + 0.15 * (x / w as f32);
                [v * 1.3, v, v * 0.8]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let profile = CameraProfile::camera_matrix_default(&metadata)
        .unwrap()
        .with_test_tables();
    let mut recipe = Recipe {
        profile: Some(Arc::new(profile)),
        contrast: 0.3,
        highlights: -0.3,
        ..Default::default()
    };
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let cancel = AtomicBool::new(false);
    let mut warm = PreviewRenderer::with_gpu(&Default::default());
    let edits: [&dyn Fn(&mut Recipe); 12] = [
        &|_| {},
        &|_| {},
        &|r| r.contrast = -0.4,
        &|r| r.whites = 0.3,
        &|r| r.blacks = -0.2,
        &|r| r.shadows = 0.4,
        &|r| r.highlights = -0.6,
        &|r| r.exposure = 0.5,
        &|r| r.shadows = -0.3,
        &|r| r.effects.dehaze = 0.3,
        &|r| r.wb = [2.2, 1., 1.7],
        &|r| r.exposure = 0.,
    ];
    let frame = |renderer: &mut PreviewRenderer, r: &Recipe| -> Result<Vec<u8>> {
        let Output::Frame(frame) =
            renderer.render_to(&image, r, 90, None, Cancel::new(&cancel), Some(&display))?
        else {
            panic!("{:?}", renderer.fallback_reason());
        };
        read_texture(renderer.gpu().unwrap(), frame.texture.texture())
    };
    for edit in edits {
        edit(&mut recipe);
        let kept = frame(&mut warm, &recipe)?;
        let fresh = frame(&mut PreviewRenderer::with_gpu(&Default::default()), &recipe)?;
        assert!(kept == fresh, "{recipe:?}");
    }
    // The camera color was kept and read, not computed per frame.
    let gpu = warm.gpu().unwrap();
    assert!(gpu.kept.iter().any(|k| k.read_once()));
    Ok(())
}

/// A develop pass recorded but never submitted, a render cancelled on the way, writes
/// no kept camera color, even once a pass over other samples is submitted: the next
/// render of its samples computes the color again rather than read what is not there.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_unsubmitted_pass_leaves_its_kept_colour_unwritten() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{
            pipeline::{Samples, Source, pixel_params::pixel_params},
            stage_cache::color_recipe,
        },
    };
    use std::sync::Arc;
    let (w, h) = (24, 16);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2., 1., 1.5],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| [0.1 + (i % w) as f32 / 60., 0.2, 0.15])
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = |step: usize| {
        Arc::new(Samples {
            width: w / step as u32,
            height: h / step as u32,
            pixels: image.pixels.iter().step_by(step).copied().collect(),
            positions: (0..w * h)
                .step_by(step)
                .map(|i| [(i % w) as f32, (i / w) as f32])
                .collect(),
        })
    };
    // A Fit and a 100% region of the same photo.
    let (fit, region) = (samples(1), samples(2));
    let recipe = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut params = pixel_params(Source::new(&image), &recipe).expect("supported recipe");
    params.color = Some(color_recipe(&recipe));
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let expected = gpu.develop(&fit, &params, Cancel::new(&cancel))?;
    // The second render of the recipe would keep the color, but is cancelled after
    // recording its pass.
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    gpu.record_develop(Input::Cpu(&fit), &params, &mut encoder);
    drop(encoder);
    // Zoomed in, the region renders and submits.
    gpu.develop(&region, &params, Cancel::new(&cancel))?;
    // Back at Fit.
    let actual = gpu.develop(&fit, &params, Cancel::new(&cancel))?;
    assert_eq!(actual.pixels, expected.pixels);
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn imported_zoom_profile_matches_cpu_and_image_space_oracle() -> Result<()> {
    use crate::{
        camera_data::Metadata,
        lens::lcp::Library,
        optics::{LensCorrection, Radial},
    };
    let mut entries = String::new();
    for (focal, fx) in [(36., 1f32), (144., 4.)] {
        let q = fx * fx * 36. / 13.;
        entries.push_str(&format!(r#"
<rdf:li stCamera:Make="Synthetic" stCamera:Lens="Zoom" stCamera:FocalLength="{focal}">
<stCamera:PerspectiveModel stCamera:FocalLengthX="{fx}" stCamera:RadialDistortParam1="{}">
<stCamera:VignetteModel stCamera:FocalLengthX="{fx}" stCamera:VignetteModelParam1="{}" stCamera:VignetteModelParam2="{}" stCamera:VignetteModelParam3="{}"/>
<stCamera:ChromaticRedGreenModel stCamera:FocalLengthX="{fx}" stCamera:RadialDistortParam1="{}"/>
<stCamera:ChromaticBlueGreenModel stCamera:FocalLengthX="{fx}" stCamera:RadialDistortParam1="{}"/>
</stCamera:PerspectiveModel></rdf:li>"#, 0.02*q, -0.6*q, 0.2*q*q, -0.1*q*q*q, 0.002*q, -0.002*q));
    }
    let text = format!(
        r#"<rdf:RDF xmlns:rdf="http://www.w3.org/1999/02/22-rdf-syntax-ns#" xmlns:stCamera="http://ns.adobe.com/photoshop/1.0/camera-profile">{entries}</rdf:RDF>"#
    );
    let library = Library::from_texts([("zoom.lcp", text.as_str())]);
    let radial = |f: fn(f32) -> f32| Radial {
        knots: (0..=32).map(|i| i as f32 / 32.).collect(),
        values: (0..=32).map(|i| f(i as f32 / 32.)).collect(),
    };
    let oracle = LensCorrection {
        distortion: Some(radial(|r| 1. + 0.02 * r * r)),
        vignetting: Some(radial(|r| {
            1. / (1. - 0.6 * r * r + 0.2 * r.powi(4) - 0.1 * r.powi(6))
        })),
        chromatic: Some([
            radial(|r| 1. + 0.002 * r * r),
            radial(|r| 1. - 0.002 * r * r),
        ]),
        ..Default::default()
    };
    for focal in [18., 36., 90., 144., 288.] {
        let mut metadata = Metadata {
            make: "Synthetic".into(),
            lens_model: "Zoom".into(),
            focal,
            ..Default::default()
        };
        metadata.width = 150;
        metadata.height = 100;
        metadata.lens_profiles = library.for_photo(&metadata);
        check_imported_profile_render(metadata, Some(oracle.clone()))?;
    }
    Ok(())
}

#[test]
#[ignore = "Requires GPU and read-only local LCP; set RAWMAKASE_LCP"]
fn installed_zoom_profile_cpu_gpu_agree() -> Result<()> {
    use crate::{camera_data::Metadata, lens::lcp::Library, optics::lcp::parse};
    let text =
        std::fs::read_to_string(std::env::var_os("RAWMAKASE_LCP").expect("set RAWMAKASE_LCP"))?;
    let entries = parse(&text)?;
    let first = &entries[0];
    let library = Library::from_texts([("local.lcp", text.as_str())]);
    let min = entries
        .iter()
        .map(|e| e.focal)
        .fold(f32::INFINITY, f32::min);
    let max = entries.iter().map(|e| e.focal).fold(0., f32::max);
    for focal in [min, (min + max) * 0.5, max] {
        let mut metadata = Metadata {
            make: first.make.clone(),
            lens_model: first.lens[0].clone(),
            focal,
            aperture: 5.6,
            width: 150,
            height: 100,
            ..Default::default()
        };
        metadata.lens_profiles = library.for_photo(&metadata);
        check_imported_profile_render(metadata, None)?;
    }
    Ok(())
}

/// A DNG's transparency mask (a panorama's empty corners) renders white alike on
/// the CPU and the GPU, through the lens warp, at Fit, full size and a region.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn a_transparency_mask_renders_white_on_the_gpu_as_on_the_cpu() -> Result<()> {
    use crate::{
        camera_data::{Coverage, Metadata},
        optics::{LensCorrection, Radial},
    };
    let knots: Vec<f32> = (0..9).map(|i| i as f32 / 8. * 1.3).collect();
    let lens = LensCorrection {
        source: "Synthetic".into(),
        distortion: Some(Radial {
            values: knots.iter().map(|r| 1. - 0.05 * r * r).collect(),
            knots,
        }),
        ..Default::default()
    };
    assert!(lens.validate());
    let (w, h) = (150u32, 100u32);
    // A corner and a band with no image, as a stitch leaves them.
    let values = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            if x + y < 60 || x > 130 { 0 } else { 255 }
        })
        .collect();
    let metadata = Metadata {
        make: "Synthetic".into(),
        width: w,
        height: h,
        lens: Some(lens),
        coverage: Some(std::sync::Arc::new(Coverage::new(w, h, values).unwrap())),
        ..Default::default()
    };
    check_lens_render(metadata, None, &|r: &mut Recipe| {
        r.lens_builtin = true;
        r.lens_profile = false;
    })
}

/// A DNG's always-on correction (warp, vignette and gain map) switched off
/// (`Recipe::lens_file_correction`) renders alike on the CPU and the GPU: neither
/// applies any of it, and the measures leave it out on both (#1289).
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn the_files_own_correction_switched_off_matches_cpu() -> Result<()> {
    use crate::{
        camera_data::Metadata,
        optics::{GainGrid, LensCorrection, Radial},
    };
    let lens = LensCorrection {
        source: LensCorrection::DNG_OPCODES.into(),
        default_on: true,
        vignetting: Radial::new(vec![0., 1.], vec![1., 1.8]),
        vignetting_measured: true,
        distortion: Radial::new(vec![0., 1.], vec![1., 0.96]),
        gain_map: Some(GainGrid {
            points: [2, 2],
            spacing: [1., 1.],
            planes: 3,
            gains: vec![1., 1.2, 1.1, 1.3, 1., 1., 1.4, 1.1, 1., 1.2, 1., 1.5],
            ..Default::default()
        }),
        centre: [0.52, 0.48],
        ..Default::default()
    };
    assert!(lens.validate());
    for on in [true, false] {
        let metadata = Metadata {
            make: "Synthetic".into(),
            width: 150,
            height: 100,
            lens: Some(lens.clone()),
            ..Default::default()
        };
        check_lens_render(metadata, None, &|r: &mut Recipe| {
            r.lens_builtin = true;
            r.lens_profile = false;
            r.lens_file_correction = on;
        })?;
    }
    Ok(())
}

/// A Lensfun-style correction (see `optics::lensfun`): tables of more knots than the
/// 64 the GPU search once allowed, and lateral CA as a function of green's source
/// radius, render alike on the CPU and the GPU at Distortion amounts 0, 100% and
/// 200%.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn long_tables_and_source_radius_aberration_match_cpu() -> Result<()> {
    use crate::{
        camera_data::Metadata,
        optics::{LensCorrection, Radial},
    };
    let n = crate::optics::Radial::MAX_KNOTS - 3;
    let table = |f: &dyn Fn(f32) -> f32| {
        // Uneven spacing, denser at the corners, as Lensfun's tables are sampled.
        let knots: Vec<f32> = (0..n)
            .map(|i| 1.3 * (i as f32 / (n - 1) as f32).sqrt())
            .collect();
        Radial {
            values: knots.iter().map(|r| f(*r)).collect(),
            knots,
        }
    };
    let lens = LensCorrection {
        source: "Lensfun: synthetic".into(),
        distortion: Some(table(&|r| 1. - 0.06 * r * r + 0.02 * r.powi(3))),
        chromatic: Some([
            table(&|r| 1.0004 + 0.0008 * r * r),
            table(&|r| 0.9996 - 0.0006 * r),
        ]),
        chromatic_at_source: true,
        vignetting: Some(table(&|r| 1. / (1. - 0.4 * r * r + 0.1 * r.powi(4)))),
        ..Default::default()
    };
    assert!(lens.validate());
    for amount in [0., 1., 2.] {
        let metadata = Metadata {
            make: "Synthetic".into(),
            width: 150,
            height: 100,
            lens: Some(lens.clone()),
            ..Default::default()
        };
        check_lens_render(metadata, None, &|r: &mut Recipe| {
            r.lens_builtin = true;
            r.lens_profile = false;
            r.lens_distortion = amount;
        })?;
    }
    Ok(())
}

fn check_imported_profile_render(
    metadata: crate::camera_data::Metadata,
    oracle: Option<crate::optics::LensCorrection>,
) -> Result<()> {
    check_lens_render(metadata, oracle, &|_| {})
}

fn check_lens_render(
    mut metadata: crate::camera_data::Metadata,
    oracle: Option<crate::optics::LensCorrection>,
    tweak: &dyn Fn(&mut Recipe),
) -> Result<()> {
    use crate::{
        camera_data::CameraImage,
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
    };
    metadata.wb = [1.; 3];
    metadata.daylight_wb = [1.; 3];
    metadata.cam_xyz = [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]];
    let (w, h) = (metadata.width, metadata.height);
    let mut recipe = Recipe {
        profile: Some(std::sync::Arc::new(
            CameraProfile::camera_matrix_default(&metadata)
                .unwrap()
                .with_test_tables(),
        )),
        lens_profile: true,
        effects: crate::model::effects::Effects {
            clarity: 0.2,
            ..Default::default()
        },
        ..Default::default()
    };
    tweak(&mut recipe);
    assert!(
        recipe.lens_correction(&metadata).is_some() || !recipe.lens_file_correction,
        "a correction must be active, unless the file's own is switched off"
    );
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let v = 0.1 + 0.03 * (i as f32 * 0.13).sin();
                [v * 1.1, v, v * 0.9]
            })
            .collect(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let cancel = AtomicBool::new(false);
    let mut cpu = PreviewRenderer::default();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    for (max_edge, region) in [(75, None), (0, None), (0, Some([10, 10, 80, 60]))] {
        let expected = cpu.render(&image, &recipe, max_edge, region, Cancel::new(&cancel))?;
        if let Some(ref oracle) = oracle {
            // Recovery captures metadata with its pixels; use an independent
            // source for the oracle rather than mutating an already rendered image.
            let mut oracle_image = image.clone();
            oracle_image.recovered = Default::default();
            oracle_image.metadata.lens = Some(oracle.clone());
            let oracle_recipe = Recipe {
                lens_profile: false,
                lens_builtin: true,
                ..recipe.clone()
            };
            let direct = PreviewRenderer::default().render(
                &oracle_image,
                &oracle_recipe,
                max_edge,
                region,
                Cancel::new(&cancel),
            )?;
            let worst = expected
                .pixels
                .iter()
                .flatten()
                .zip(direct.pixels.iter().flatten())
                .map(|(a, b)| (a - b).abs())
                .fold(0f32, f32::max);
            assert!(worst < 2e-5, "image-space oracle differs by {worst}");
        }
        let display = super::Display {
            slot: if region.is_some() {
                super::Slot::Region
            } else {
                super::Slot::Whole
            },
            clipping: crate::rendered::ClipOverlay::NONE,
            monitor: None,
            navigator: None,
            thumbnail: None,
            scope: None,
            samples: false,
            pixels: false,
        };
        let Output::Frame(frame) = gpu.render_to(
            &image,
            &recipe,
            max_edge,
            region,
            Cancel::new(&cancel),
            Some(&display),
        )?
        else {
            panic!("GPU fallback: {:?}", gpu.fallback_reason());
        };
        let processor = gpu.gpu().unwrap();
        assert!(!processor.resident.as_ref().unwrap().samples.is_empty());
        let actual = read_texture(processor, frame.texture.texture())?;
        let expected = expected.rgb8();
        assert_eq!(actual.len(), expected.len());
        let worst = actual
            .iter()
            .zip(&expected)
            .map(|(a, b)| a.abs_diff(*b))
            .max()
            .unwrap();
        assert!(worst <= 1, "CPU/GPU differ by {worst}");
    }
    Ok(())
}

/// Compares an HDR master's float values: relative to the value, or to 1% of graphics
/// white below it. Returns the largest, the 99.9th percentile and the mean difference.
fn hdr_differences(actual: &[[f32; 3]], expected: &[[f32; 3]]) -> (f32, f32, f32) {
    let d: Vec<f32> = actual
        .iter()
        .flatten()
        .zip(expected.iter().flatten())
        .map(|(a, b)| (a - b).abs() / b.abs().max(0.01))
        .collect();
    let mean = d.iter().sum::<f32>() / d.len() as f32;
    let mut sorted = d;
    sorted.sort_by(f32::total_cmp);
    (
        sorted[sorted.len() - 1],
        sorted[sorted.len() * 999 / 1000],
        mean,
    )
}

/// A photo of grays and colors from deep shadow to six stops above graphics white,
/// with a camera-matrix profile (the default tone curve, whose HDR extension is the
/// measured one), and its samples at full size.
fn hdr_fixture() -> (
    crate::camera_data::CameraImage,
    std::sync::Arc<crate::develop::pipeline::Samples>,
) {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::develop::pipeline::Samples;
    let (w, h) = (256u32, 16u32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            // log2 scene value from −12 to +6 across, a color per row.
            let v = (x as f32 / (w - 1) as f32 * 18. - 12.).exp2();
            let tint =
                [[1., 1., 1.], [1., 0.6, 0.3], [0.3, 0.7, 1.], [0.9, 1., 0.2]][(y % 4) as usize];
            tint.map(|t| v * t)
        })
        .collect();
    let image = CameraImage {
        width: w,
        height: h,
        pixels: pixels.clone().into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = std::sync::Arc::new(Samples {
        width: w,
        height: h,
        pixels,
        positions: (0..w * h)
            .map(|i| [(i % w) as f32, (i / w) as f32])
            .collect(),
    });
    (image, samples)
}

/// The recipes an HDR master is rendered with in the parity tests: the default, and
/// the controls the GPU port renders (Exposure, Whites, Blacks, white balance)
/// at several limits.
fn hdr_recipes(image: &crate::camera_data::CameraImage) -> Vec<Recipe> {
    use crate::camera_profiles::CameraProfile;
    let mut base = Recipe {
        profile: CameraProfile::camera_matrix_default(&image.metadata).map(std::sync::Arc::new),
        sharpening: 0.,
        ..Default::default()
    };
    base.hdr.enabled = true;
    base.hdr.limit = 4.;
    let variants = [
        Recipe::clone(&base),
        Recipe {
            exposure: 1.3,
            ..base.clone()
        },
        Recipe {
            exposure: -0.7,
            whites: -0.6,
            ..base.clone()
        },
        Recipe {
            whites: -1.,
            blacks: 0.5,
            ..base.clone()
        },
        // Positive Whites, which follows the photo's level.
        Recipe {
            whites: 0.4,
            ..base.clone()
        },
        // Clarity, the SDR operator unclipped.
        Recipe {
            effects: crate::model::effects::Effects {
                clarity: 0.45,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        // Negative Clarity, stronger beside light above white.
        Recipe {
            effects: crate::model::effects::Effects {
                clarity: -0.5,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        // Dehaze, the SDR operator unclipped, both ways.
        Recipe {
            effects: crate::model::effects::Effects {
                dehaze: 0.9,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        Recipe {
            effects: crate::model::effects::Effects {
                dehaze: -0.25,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        Recipe {
            blacks: -0.8,
            incremental_temperature: 20.,
            incremental_tint: -10.,
            ..base.clone()
        },
        // The SDR rendition's sliders, which never change the master.
        Recipe {
            hdr: crate::model::hdr::HdrSettings {
                sdr: crate::model::hdr::SdrRendition {
                    brightness: 0.5,
                    contrast: -0.3,
                    blend: 0.4,
                    ..Default::default()
                },
                ..base.hdr
            },
            ..base.clone()
        },
        // Shadows, the local tone map on scene values, unclipped above white.
        Recipe {
            shadows: 0.7,
            ..base.clone()
        },
        Recipe {
            shadows: -0.5,
            exposure: 0.6,
            ..base.clone()
        },
        // Positive Highlights, the rule's lift saturating under the sensor's white above
        // white (`hdr_highlights`), alone and with Shadows.
        Recipe {
            highlights: 0.5,
            ..base.clone()
        },
        Recipe {
            highlights: 1.,
            shadows: 0.4,
            exposure: -0.5,
            ..base.clone()
        },
        // Negative Highlights, the rule's pull as in SDR, alone and with Exposure.
        Recipe {
            highlights: -1.,
            ..base.clone()
        },
        Recipe {
            highlights: -0.5,
            exposure: 0.8,
            ..base.clone()
        },
    ];
    // Contrast, positive and negative, Levels, the point and parametric curves, and all
    // of them together, after the profile's finish.
    let mut parametric = base.clone();
    parametric.effects.parametric = [0.3, -0.2, 0.25, -0.15];
    let mut curves = base.clone();
    curves.curve.points = vec![[0., 0.04], [0.3, 0.26], [0.7, 0.78], [1., 0.95]];
    let mut levels = base.clone();
    (levels.black_point, levels.white_point, levels.midtone) = (0.04, 1., 1.15);
    // Channel curves after the master curve: one that brightens red and one that
    // darkens blue, whose end slope is steeper than the identity.
    let mut channels = curves.clone();
    channels.effects.channels[0].points = vec![[0., 0.], [0.5, 0.63], [1., 1.]];
    channels.effects.channels[2].points = vec![[0., 0.], [0.5, 0.39], [1., 1.]];
    // Refine Saturation at 0%, 50% (strong S-curve) and 60% (gentle S-curve), light
    // above white included.
    let mut refine = curves.clone();
    refine.curve.points = vec![
        [0., 0.],
        [64. / 255., 28. / 255.],
        [128. / 255., 128. / 255.],
        [192. / 255., 228. / 255.],
        [1., 1.],
    ];
    let mut refine_0 = refine.clone();
    refine_0.curve_saturation = 0.0;
    refine.curve_saturation = 0.5;
    let mut refine_60 = curves.clone();
    refine_60.curve_saturation = 0.6;
    let mut together = curves.clone();
    together.contrast = 0.35;
    together.effects.parametric = parametric.effects.parametric;
    (together.black_point, together.white_point, together.midtone) = (0.02, 1., 0.9);
    // The color stage: Saturation up and fading to gray, Vibrance, the color mixer's
    // hue and saturation bands, and black & white.
    let mut bands = base.clone();
    bands.hsl[0] = [0.4, 0.5, 0.];
    bands.hsl[4] = [-0.3, -0.6, 0.];
    // Band Luminance, by each channel's level and lifted where the curve brightens,
    // with and without other changes.
    let mut luminance = base.clone();
    luminance.hsl[1][2] = 1.;
    luminance.hsl[2][2] = 0.4;
    luminance.hsl[5][2] = -1.;
    let mut luminance_mixed = bands.clone();
    luminance_mixed.hsl[1][2] = -0.35;
    luminance_mixed.saturation = -0.8;
    let mut mono = base.clone();
    mono.effects.monochrome = true;
    mono.effects.gray_mix = [0.3, -0.7, 0.1, 0.2, -0.2, 0.9, 0., -0.4];
    // Color grading in its HDR domain: tints and Luminance in every region, under
    // Blending and Balance, after the color mixer.
    let mut graded = base.clone();
    graded.grading = [[0.58, 0.4, 0.2], [0.08, 0.3, -0.3], [0.11, 0.6, 0.5]];
    graded.effects.global_grade = [0.6, 0.25, -0.2];
    graded.effects.blending = 0.8;
    graded.effects.balance = -0.3;
    let mut graded_mixed = bands.clone();
    graded_mixed.grading[2] = [0.6, 0.5, -0.6];
    graded_mixed.saturation = 0.3;
    // Grading tones the black & white gray (#1187).
    let mut graded_mono = graded.clone();
    graded_mono.effects.monochrome = true;
    graded_mono.effects.gray_mix = mono.effects.gray_mix;
    let variants = variants.into_iter().chain([
        Recipe {
            saturation: 0.4,
            ..base.clone()
        },
        Recipe {
            saturation: -0.8,
            vibrance: 0.3,
            ..base.clone()
        },
        Recipe {
            vibrance: 0.6,
            ..base.clone()
        },
        bands,
        luminance,
        luminance_mixed,
        mono,
        graded,
        graded_mixed,
        graded_mono,
        // Texture: its image made on the CPU, as for the SDR rendition, then sampled on
        // the device (it changes this fixture's master by up to 0.8 of a value).
        Recipe {
            effects: crate::model::effects::Effects {
                texture: 0.5,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        Recipe {
            effects: crate::model::effects::Effects {
                texture: -0.6,
                ..base.effects.clone()
            },
            ..base.clone()
        },
        Recipe {
            contrast: 0.45,
            ..base.clone()
        },
        Recipe {
            contrast: -0.6,
            ..base.clone()
        },
        levels,
        curves,
        parametric,
        channels,
        refine_0,
        refine,
        refine_60,
        together,
    ]);
    // Steep curves: the master's, and two channels', which stay at 16 times white, one
    // from a single step on.
    let mut steep = base.clone();
    steep.curve.points = vec![[0., 0.], [0.5, 0.3], [1., 1.]];
    steep.effects.channels[1].points = [[0, 0], [127, 100], [128, 500]]
        .map(|p| p.map(|v: i32| v as f32 / 255.))
        .to_vec();
    steep.effects.channels[2].points = vec![[0., 0.], [0.5, 0.35], [1., 1.]];
    // Curves whose last point is left of white, continued from it: the master's, and
    // a channel's.
    let mut left = base.clone();
    left.curve.points = vec![[0., 0.], [0.5, 0.5], [0.9, 0.94]];
    left.effects.channels[0].points = vec![[0., 0.], [0.78, 0.8]];
    // Curves with points above white: the master's, and a channel's.
    let mut above = base.clone();
    above.curve.points = vec![[0., 0.], [0.48, 0.64], [0.82, 1.21], [1.6, 1.96]];
    above.effects.channels[1].points = vec![[0., 0.], [1., 0.9], [1.96, 1.8]];
    let variants: Vec<Recipe> = (variants.into_iter()).chain([steep, left, above]).collect();
    // Looks, a table and a curve: one that lifts and ends at white (Lifted), one that
    // ends below it (Extended); and an HDR profile with 3D tables.
    let profile = base.profile.as_deref().unwrap().clone();
    let with = |profile: CameraProfile| Recipe {
        profile: Some(std::sync::Arc::new(profile)),
        ..base.clone()
    };
    let variants = variants.into_iter().chain([
        with(profile.clone().with_test_look(
            8,
            |v| 0.9 + 0.25 * v,
            &[[0., 0.06], [0.5, 0.62], [1., 1.]],
        )),
        with(profile.clone().with_test_look(
            8,
            |v| 1.1 - 0.2 * v,
            &[[0., 0.], [0.4, 0.45], [1., 0.86]],
        )),
        with(profile.clone().as_hdr_for_test()),
        with(profile.clone().with_test_hdr_tables()),
        // An ordinary profile's sRGB-encoded 3D look table, as camera-matching
        // profiles have.
        with(profile.clone().with_test_srgb_look()),
        // A linear one, as Adobe Standard's: its hue shift fades above scene value 1.
        with(profile.clone().with_test_linear_look()),
        // An HDR profile's, as Nikon's Camera Standard HDR has: on the overrange
        // encoding.
        with(profile.clone().with_test_srgb_look().as_hdr_for_test()),
        Recipe {
            exposure: 0.6,
            ..with(profile.clone().with_test_hdr_tables().as_hdr_for_test())
        },
        // A look's channel curves after its curve, each by its own rule: red lifted and
        // ending at white, green unchanged, blue ending below white.
        with(
            profile
                .clone()
                .with_test_look(8, |v| 0.9 + 0.25 * v, &[[0., 0.06], [0.5, 0.62], [1., 1.]])
                .with_test_look_channels([
                    &[[0., 0.12], [0.5, 0.59], [1., 1.]],
                    &[[0., 0.], [1., 1.]],
                    &[[0., 0.], [0.5, 0.43], [1., 0.9]],
                ]),
        ),
        // The same with the user's own curves: on a channel the look changes (red,
        // after which the look's applies once) and on one it leaves alone (green).
        {
            let mut r = with(
                profile
                    .clone()
                    .with_test_look(8, |v| 0.9 + 0.25 * v, &[[0., 0.06], [0.5, 0.62], [1., 1.]])
                    .with_test_look_channels([
                        &[[0., 0.12], [0.5, 0.59], [1., 1.]],
                        &[[0., 0.], [1., 1.]],
                        &[[0., 0.], [0.5, 0.43], [1., 0.9]],
                    ]),
            );
            r.effects.channels[0].points = vec![[0., 0.], [0.5, 0.63], [1., 1.]];
            r.effects.channels[1].points = vec![[0., 0.], [0.5, 0.4], [1., 1.]];
            r
        },
        // The same channel curves on a look whose own curve is the identity.
        with(
            profile
                .clone()
                .with_test_look(1, |_| 1., &[[0., 0.], [1., 1.]])
                .with_test_look_channels([
                    &[[0., 0.12], [0.5, 0.59], [1., 1.]],
                    &[[0., 0.], [1., 1.]],
                    &[[0., 0.], [0.5, 0.43], [1., 0.9]],
                ]),
        ),
        // An HDR profile with a look: the look's table and curve after its own.
        with(
            profile
                .clone()
                .with_test_hdr_tables()
                .as_hdr_for_test()
                .with_test_look(8, |v| 0.95 + 0.1 * v, &[[0., 0.], [0.5, 0.55], [1., 0.9]]),
        ),
    ]);
    // Looks with an RGB table of each kind (1D and 3D, each encoding and gamut mode) at
    // amounts below, at and above its own, on overrange-encoded values after the color
    // mixer; one with an identity curve, and one with Saturation before it.
    let rgb_looks = profile
        .clone()
        .with_test_look(8, |v| 1.05 - 0.1 * v, &[[0., 0.], [0.5, 0.56], [1., 1.]])
        .with_test_rgb_tables()
        .into_iter()
        .chain(
            profile
                .with_test_look(1, |_| 1., &[[0., 0.], [1., 1.]])
                .with_test_rgb_tables()
                .into_iter()
                .take(2),
        )
        .map(with)
        .collect::<Vec<_>>();
    let saturated = Recipe {
        saturation: 0.3,
        ..rgb_looks[1].clone()
    };
    let variants = variants.chain(rgb_looks).chain([saturated]);
    variants
        .map(|mut r| {
            if r.whites < -0.9 {
                r.hdr.limit = 8.;
            }
            r.resolved_hdr(&image.metadata).into_owned()
        })
        .collect()
}

/// The HDR master's per-pixel stage on the GPU agrees with the CPU reference in float
/// space, above graphics white too: the scene tone stage's HDR Whites and Blacks and
/// the profile's measured HDR tone curve.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_develop_matches_cpu_hdr_master() -> Result<()> {
    use crate::develop::pipeline::{Source, develop_samples, pixel_params::pixel_params_hdr};
    let (image, samples) = hdr_fixture();
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    for (i, recipe) in hdr_recipes(&image).iter().enumerate() {
        let empty = crate::develop::filters::ResolvedFilters::none();
        let params =
            pixel_params_hdr(source, recipe, &empty).expect("the GPU port covers this master");
        let expected = develop_samples(source, recipe, &samples, Cancel::new(&cancel), None)?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let top = expected
            .pixels
            .iter()
            .flatten()
            .copied()
            .fold(0f32, f32::max);
        assert!(top > 2., "recipe {i}: the master reaches {top}");
        // A neutral color's hue is undefined: under the color stage both renders give
        // its float noise a hue, each its own, and the grids change value with hue even
        // at no saturation. Its pixels are left out of those recipes' comparison.
        let colour = recipe.saturation != 0.
            || recipe.vibrance != 0.
            || recipe.hsl.iter().flatten().any(|v| *v != 0.)
            || recipe.effects.monochrome;
        let compared = |pixels: &[[f32; 3]]| -> Vec<[f32; 3]> {
            pixels
                .iter()
                .zip(&samples.pixels)
                .filter(|(_, s)| !colour || s[0] != s[1] || s[1] != s[2])
                .map(|(p, _)| *p)
                .collect()
        };
        let (max, p999, mean) =
            hdr_differences(&compared(&actual.pixels), &compared(&expected.pixels));
        eprintln!("recipe {i}: max {max:.6}, 99.9% {p999:.6}, mean {mean:.8}");
        assert!(
            p999 < 2e-3 && max < 1e-2 && mean < 2e-4,
            "recipe {i}: max {max}, 99.9% {p999}, mean {mean}"
        );
    }
    // A converted raw's master is refused with an ordinary and with an HDR profile:
    // the port renders none, and its SDR rendition is the print, on the GPU with an
    // ordinary profile (`gpu_develop_matches_cpu_pixel_stage`), on the CPU with an
    // HDR one, whose 3D tables the SDR port leaves to it.
    let base = hdr_recipes(&image).remove(0);
    let ordinary = base.profile.as_deref().unwrap().clone();
    for profile in [ordinary.clone(), ordinary.as_hdr_for_test()] {
        let hdr = profile.is_hdr();
        let converted = Recipe {
            negative: Some(crate::model::negative::NegativeConversion::new(
                crate::model::negative::FilmType::Colour,
            )),
            profile: Some(std::sync::Arc::new(profile)),
            ..base.clone()
        };
        let master = converted.resolved_hdr(&image.metadata).into_owned();
        let empty = crate::develop::filters::ResolvedFilters::none();
        assert!(pixel_params_hdr(source, &master, &empty).is_none(), "{hdr}");
        let sdr = converted.resolved(&image.metadata).into_owned();
        assert_eq!(
            crate::develop::pipeline::pixel_params::pixel_params(source, &sdr).is_some(),
            !hdr
        );
    }
    Ok(())
}

/// Reads a presented HDR texture (Rgba16Float) back as RGB floats.
fn read_hdr_texture(gpu: &Processor, texture: &wgpu::Texture) -> Result<Vec<[f32; 3]>> {
    let unhalf = |h: u16| -> f32 {
        let sign = if h & 0x8000 != 0 { -1. } else { 1. };
        let exponent = i32::from((h >> 10) & 0x1f);
        let mantissa = f32::from(h & 0x3ff);
        match exponent {
            0 => sign * mantissa * 2f32.powi(-24),
            31 => f32::NAN,
            _ => sign * (1. + mantissa / 1024.) * 2f32.powi(exponent - 15),
        }
    };
    let row = (texture.width() * 8).next_multiple_of(wgpu::COPY_BYTES_PER_ROW_ALIGNMENT);
    let buffer = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: None,
        size: row as u64 * texture.height() as u64,
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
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
    gpu.queue.submit([encoder.finish()]);
    buffer.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    let bytes = buffer.slice(..).get_mapped_range()?;
    Ok(bytes
        .chunks_exact(row as usize)
        .flat_map(|r| r[..texture.width() as usize * 8].as_chunks::<8>().0.iter())
        .map(|p| {
            let h = |i: usize| unhalf(u16::from_ne_bytes([p[2 * i], p[2 * i + 1]]));
            [h(0), h(1), h(2)]
        })
        .collect())
}

/// The clipping warning (J) and Visualize HDR's overlay of an edit with HDR on,
/// drawn by the GPU into its HDR master's preview for the window
/// (`PreviewRenderer::set_hdr_marks`): each pixel [`hdr_clipping_mark`] marks on the
/// same master read back takes that color, opaque, as the CPU overlay draws it over
/// the photo; every other pixel, those outside a turned photo included, is the
/// preview presented without marks. At full size, Fit and a 100% region, for the
/// warning's light and shadows, Visualize HDR, and the warning judged at a headroom
/// of 1, 2 and past the limit.
///
/// [`hdr_clipping_mark`]: crate::rendered::hdr_clipping_mark
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn hdr_clipping_marks_presented_on_the_gpu_follow_the_cpus_rule() -> Result<()> {
    use crate::develop::{HdrMarks, PreviewRenderer};
    use crate::rendered::hdr_clipping_mark;
    let (image, _) = hdr_fixture();
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    assert!(renderer.gpu().is_some(), "{:?}", renderer.fallback_reason());
    let display = |slot| super::Display {
        slot,
        clipping: Default::default(),
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let mut recipes = hdr_recipes(&image);
    recipes[1].sharpening = 0.6;
    let mut turned = recipes[1].clone();
    turned.transform.rotate = 10.;
    turned.transform.scale = 0.8;
    recipes.push(turned);
    // The display's headroom the preview is held to.
    let held = 4.;
    for (i, recipe) in recipes.iter().enumerate() {
        let peak = recipe.hdr.peak();
        let marks = |highlights, shadows, visualize, headroom| HdrMarks {
            highlights,
            shadows,
            visualize,
            headroom,
        };
        for (what, max_edge, region) in [
            ("whole", 0, None),
            ("fit", 64, None),
            ("region", 0, Some([37, 3, 150, 9])),
        ] {
            let slot = match region {
                Some(_) => super::Slot::Region,
                None => super::Slot::Whole,
            };
            let present = |renderer: &mut PreviewRenderer, marks| -> Result<Vec<[f32; 3]>> {
                renderer.set_hdr_marks(marks);
                let frame = renderer
                    .render_hdr_to(
                        &image,
                        recipe,
                        max_edge,
                        region,
                        held,
                        Cancel::NEVER,
                        &display(slot),
                    )?
                    .unwrap_or_else(|| panic!("recipe {i}: {:?}", renderer.fallback_reason()));
                read_hdr_texture(renderer.gpu().unwrap(), frame.texture.texture())
            };
            let plain = present(&mut renderer, None)?;
            let master = renderer.read_master(&image, recipe, max_edge, region, Cancel::NEVER)?;
            assert_eq!(master.pixels.len(), plain.len(), "recipe {i} {what}");
            for marks in [
                marks(true, false, false, 2.),
                marks(false, true, false, 1.),
                marks(true, true, false, 1.),
                marks(true, true, false, 2. * peak),
                marks(false, false, true, 1.),
                marks(false, true, true, 1.),
            ] {
                let case = format!("recipe {i} {what} {marks:?}");
                let shown = present(&mut renderer, Some(marks))?;
                let mut marked = 0;
                for (k, ((s, p), m)) in shown.iter().zip(&plain).zip(&master.pixels).enumerate() {
                    let rule = hdr_clipping_mark(
                        *m,
                        marks.highlights,
                        marks.shadows,
                        marks.visualize,
                        marks.headroom,
                        peak,
                    );
                    match rule {
                        Some(c) => {
                            marked += 1;
                            let want = c.map(|v| f32::from(v) / 255.);
                            let off = (0..3).map(|c| (s[c] - want[c]).abs()).fold(0., f32::max);
                            assert!(off <= 1e-3, "{case}: pixel {k} {s:?}, marked {want:?}");
                        }
                        None => assert_eq!(s, p, "{case}: pixel {k} unmarked"),
                    }
                }
                if i == 1 && region.is_none() {
                    assert!(
                        marked > 0 && marked < shown.len(),
                        "{case}: {marked} marked"
                    );
                }
            }
        }
    }
    renderer.set_hdr_marks(None);
    Ok(())
}

/// An HDR master's preview presented on the GPU is the CPU master, sharpened and
/// limited, as extended sRGB held to the display's headroom: at full size and in a
/// 100% region, against `render_hdr` and `render_hdr_region`. A Fit from the pyramid
/// renders at its size. AI Denoise renders from the same source as the CPU master's.
/// A master the port doesn't cover is left to the CPU.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn presented_hdr_previews_match_the_cpu_master() -> Result<()> {
    use crate::color::hdr_output::extended_srgb;
    use crate::develop::{PreviewRenderer, render_hdr, render_hdr_region};
    let (image, _) = hdr_fixture();
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    let cancel = AtomicBool::new(false);
    let display = |slot| super::Display {
        slot,
        clipping: Default::default(),
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let mut recipes = hdr_recipes(&image);
    let mut sharpened = recipes[1].clone();
    sharpened.sharpening = 0.6;
    recipes.push(sharpened);
    // AI Denoise at 60%, from a source with its own noise, sharpened.
    let mut denoised = recipes[1].clone();
    denoised.ai_denoise.enabled = true;
    denoised.ai_denoise.amount = 0.6;
    denoised.sharpening = 0.6;
    recipes.push(denoised);
    let source = crate::camera_data::CameraImage {
        pixels: (image.pixels.iter().enumerate())
            .map(|(k, p)| p.map(|v| v * (0.8 + (k % 7) as f32 * 0.05)))
            .collect(),
        ..image.clone()
    };
    let ai = crate::develop::AiSource::recover(source, Cancel::NEVER)?;
    for (i, recipe) in recipes.iter().enumerate() {
        let valid = recipe.checked()?;
        let ai = recipe.ai_denoise.enabled.then_some(&ai);
        renderer.set_ai(ai.cloned());
        for headroom in [4., 40.] {
            for region in [None, Some([37, 3, 150, 9])] {
                let expected = match region {
                    None => render_hdr(&image, &valid, ai, 0, Cancel::NEVER)?,
                    Some(r) => render_hdr_region(&image, &valid, ai, r, Cancel::NEVER)?,
                };
                let slot = if region.is_some() {
                    super::Slot::Region
                } else {
                    super::Slot::Whole
                };
                let frame = renderer
                    .render_hdr_to(
                        &image,
                        recipe,
                        0,
                        region,
                        headroom,
                        Cancel::new(&cancel),
                        &display(slot),
                    )?
                    .unwrap_or_else(|| panic!("recipe {i}: {:?}", renderer.fallback_reason()));
                assert_eq!(frame.texture.size(), [expected.width, expected.height]);
                let actual = read_hdr_texture(renderer.gpu().unwrap(), frame.texture.texture())?;
                let wanted: Vec<[f32; 3]> = expected
                    .pixels
                    .iter()
                    .map(|p| extended_srgb(*p, headroom))
                    .collect();
                let top = wanted.iter().flatten().copied().fold(0f32, f32::max);
                assert!(top > 1.2, "recipe {i}: shown up to {top}");
                // As in the pixel stage's test: under the color stage, a neutral color's
                // undefined hue is left out.
                let colour = recipe.saturation != 0.
                    || recipe.vibrance != 0.
                    || recipe.hsl.iter().flatten().any(|v| *v != 0.)
                    || recipe.effects.monochrome;
                let [ox, oy, ..] = region.unwrap_or([0; 4]);
                let neutral = |k: usize| {
                    let (x, y) = (k as u32 % expected.width, k as u32 / expected.width);
                    let s = image.pixels[((y + oy) * image.width + x + ox) as usize];
                    s[0] == s[1] && s[1] == s[2]
                };
                let d: Vec<f32> = actual
                    .iter()
                    .zip(&wanted)
                    .enumerate()
                    .filter(|(k, _)| !colour || !neutral(*k))
                    .flat_map(|(_, (a, b))| {
                        (0..3).map(move |c| (a[c] - b[c]).abs() / b[c].abs().max(0.05))
                    })
                    .collect();
                let mut sorted = d;
                sorted.sort_by(f32::total_cmp);
                let (p999, max) = (sorted[sorted.len() * 999 / 1000], sorted[sorted.len() - 1]);
                eprintln!(
                    "recipe {i}, headroom {headroom}, {region:?}: max {max:.5}, 99.9% {p999:.5}"
                );
                assert!(
                    p999 < 5e-3 && max < 2e-2,
                    "recipe {i}, headroom {headroom}, {region:?}: max {max}, 99.9% {p999}"
                );
            }
        }
        // Fit, from the pyramid: the master's size, values within its range.
        let fit = renderer
            .render_hdr_to(
                &image,
                recipe,
                64,
                None,
                4.,
                Cancel::new(&cancel),
                &display(super::Slot::Whole),
            )?
            .expect("a Fit of the master");
        assert_eq!(fit.texture.size(), [64, 4]);
        let shown = read_hdr_texture(renderer.gpu().unwrap(), fit.texture.texture())?;
        let top = crate::color::srgb_encode(4.);
        assert!(
            shown
                .iter()
                .flatten()
                .all(|v| v.is_finite() && *v <= top + 1e-2)
        );
    }
    // An SDR edit is left to the CPU.
    renderer.set_ai(None);
    let mut sdr = recipes[0].clone();
    sdr.hdr.enabled = false;
    let none = renderer.render_hdr_to(
        &image,
        &sdr,
        0,
        None,
        4.,
        Cancel::new(&cancel),
        &display(super::Slot::Whole),
    )?;
    assert!(none.is_none());
    Ok(())
}

/// A 256 × 16 HDR file (PQ) whose light runs from 2^-10 to 2^5 times graphics white
/// across, a color per row, paired with its SDR rendition as the decoder pairs them.
fn hdr_file_fixture() -> crate::camera_data::CameraImage {
    use crate::camera_data::{CameraImage, HdrLight, Metadata, Source};
    let (w, h) = (256u32, 16u32);
    let light: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let v = (x as f32 / (w - 1) as f32 * 15. - 10.).exp2();
            let tint =
                [[1., 1., 1.], [1., 0.6, 0.3], [0.3, 0.7, 1.], [0.9, 1., 0.2]][(y % 4) as usize];
            tint.map(|t| v * t)
        })
        .collect();
    let hdr = HdrLight::new(
        w,
        h,
        light.clone(),
        crate::color::hdr_output::HdrTransfer::Pq,
    )
    .unwrap();
    let metadata = Metadata {
        width: w,
        height: h,
        raw_width: w,
        raw_height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        source: Source::Rendered,
        ..Default::default()
    };
    CameraImage {
        width: w,
        height: h,
        recovered: Default::default(),
        pixels: light.iter().map(|p| p.map(|v| v.clamp(0., 1.))).collect(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
    .with_hdr(std::sync::Arc::new(hdr))
    .unwrap()
}

/// An HDR file's master presented on the GPU is the CPU master (`render_hdr` and
/// `render_hdr_region`, from the pseudo-scene of its light) at its own settings, with
/// Exposure (a gain of the light, a new scene for each), the HDR limit, and Rotate and
/// crop, at full size and in a 100% region. A Fit and a 100% drag's preview render
/// from reduced light at their sizes; a master the file refuses is left to the CPU.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn presented_hdr_files_match_the_cpu_master() -> Result<()> {
    use crate::color::hdr_output::extended_srgb;
    use crate::develop::{PreviewRenderer, render_hdr, render_hdr_region};
    use crate::model::recipe::Recipe;
    let image = hdr_file_fixture();
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    let cancel = AtomicBool::new(false);
    let display = |slot| super::Display {
        slot,
        clipping: Default::default(),
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let base = Recipe::for_new_rendered(&image.metadata);
    assert!(base.hdr.is_active());
    let mut recipes = vec![base.clone()];
    for exposure in [1., -0.7] {
        let mut r = base.clone();
        r.exposure = exposure;
        recipes.push(r);
    }
    let mut limited = base.clone();
    limited.hdr.limit = 3.;
    recipes.push(limited);
    let mut turned = base.clone();
    turned.rotation = 1;
    turned.crop = [0.1, 0., 0.9, 1.];
    turned.exposure = 0.5;
    recipes.push(turned);
    for (i, recipe) in recipes.iter().enumerate() {
        let valid = recipe.checked()?;
        let full = crate::develop::Geometry::new(&image, &valid.resolved_hdr(&image.metadata), 0);
        // A region within the photo as the recipe lays it out.
        let inside = match full.width > full.height {
            true => [37, 3, 150, 9],
            false => [3, 37, 9, 150],
        };
        for headroom in [4., 40.] {
            for region in [None, Some(inside)] {
                let expected = match region {
                    None => render_hdr(&image, &valid, None, 0, Cancel::NEVER)?,
                    Some(r) => render_hdr_region(&image, &valid, None, r, Cancel::NEVER)?,
                };
                let slot = if region.is_some() {
                    super::Slot::Region
                } else {
                    super::Slot::Whole
                };
                let frame = renderer
                    .render_hdr_to(
                        &image,
                        recipe,
                        0,
                        region,
                        headroom,
                        Cancel::new(&cancel),
                        &display(slot),
                    )?
                    .unwrap_or_else(|| panic!("recipe {i}: {:?}", renderer.fallback_reason()));
                assert_eq!(
                    frame.texture.size(),
                    [expected.width, expected.height],
                    "recipe {i}"
                );
                let actual = read_hdr_texture(renderer.gpu().unwrap(), frame.texture.texture())?;
                let wanted: Vec<[f32; 3]> = expected
                    .pixels
                    .iter()
                    .map(|p| extended_srgb(*p, headroom))
                    .collect();
                let top = wanted.iter().flatten().copied().fold(0f32, f32::max);
                assert!(top > 1.2, "recipe {i}: shown up to {top}");
                let mut d: Vec<f32> = actual
                    .iter()
                    .zip(&wanted)
                    .flat_map(|(a, b)| {
                        (0..3).map(move |c| (a[c] - b[c]).abs() / b[c].abs().max(0.05))
                    })
                    .collect();
                d.sort_by(f32::total_cmp);
                let (p999, max) = (d[d.len() * 999 / 1000], d[d.len() - 1]);
                eprintln!(
                    "file recipe {i}, headroom {headroom}, {region:?}: max {max:.5}, 99.9% {p999:.5}"
                );
                assert!(
                    p999 < 5e-3 && max < 2e-2,
                    "file recipe {i}, headroom {headroom}, {region:?}: max {max}, 99.9% {p999}"
                );
            }
        }
        // Fit, from light reduced to twice its edge: the size the CPU preview has,
        // close to it.
        let fit = renderer
            .render_hdr_to(
                &image,
                recipe,
                64,
                None,
                4.,
                Cancel::new(&cancel),
                &display(super::Slot::Whole),
            )?
            .expect("a Fit of the master");
        let cpu = crate::develop::render_hdr_preview(&image, &valid, None, 64, Cancel::NEVER)?;
        assert_eq!(fit.texture.size(), [cpu.width, cpu.height], "recipe {i}");
        let shown = read_hdr_texture(renderer.gpu().unwrap(), fit.texture.texture())?;
        let luma = |p: &[f32; 3]| p[0] + p[1] + p[2];
        let mean = |v: &mut dyn Iterator<Item = f32>| {
            let (n, s) = v.fold((0, 0.), |(n, s), x| (n + 1, s + x));
            s / n as f32
        };
        let gpu_mean = mean(&mut shown.iter().map(luma));
        let cpu_mean = mean(&mut cpu.pixels.iter().map(|p| luma(&extended_srgb(*p, 4.))));
        assert!(
            (gpu_mean / cpu_mean - 1.).abs() < 0.02,
            "recipe {i}: Fit mean {gpu_mean} against {cpu_mean}"
        );
        // A 100% drag's preview renders too.
        let drag = renderer.render_hdr_region_preview_to(
            &image,
            recipe,
            [0, 0, full.width, full.height],
            4.,
            Cancel::new(&cancel),
            &display(super::Slot::Region),
        )?;
        assert!(drag.is_some(), "recipe {i}: a drag preview");
    }
    // A master the file refuses (Contrast is not measured on HDR files) is left to the
    // CPU, as is the file's SDR rendition.
    let mut refused = base.clone();
    refused.contrast = 0.2;
    let mut sdr = base;
    sdr.hdr.enabled = false;
    for recipe in [refused, sdr] {
        let none = renderer.render_hdr_to(
            &image,
            &recipe,
            0,
            None,
            4.,
            Cancel::new(&cancel),
            &display(super::Slot::Whole),
        )?;
        assert!(none.is_none());
    }
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_local_laplacian_guided_upsampling_matches_cpu_across_edges() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
    };
    use std::sync::Arc;
    // Larger than MAP_EDGE (512) so the 512x64 map upsamples 2x, covering sharp
    // odd-pixel edges, soft bokeh ramps, isolated multi-stop outliers, Clarity-only
    // (`guided_off < 0`), and combined Highlights + Clarity grid offsets on GPU and CPU.
    let (w, h) = (1024, 128);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                // Include isolated 1-pixel multi-stop outliers (`(512, 64)` dark speck in
                // the bright square and `(60, 64)` bright specular in the -6 EV frame) and
                // a soft bokeh ramp across the top strip (`y < 24`).
                let lum = if x == 512 && y == 64 {
                    (-9f32).exp2()
                } else if x == 60 && y == 64 {
                    1.0
                } else if y < 24 && (280..360).contains(&x) {
                    let t = (x - 280) as f32 / 80.;
                    let s = t * t * (3. - 2. * t);
                    (-3.5 * s).exp2()
                } else if (381..643).contains(&x) && (25..103).contains(&y) {
                    0.9
                } else if x < 120 || x >= w - 120 {
                    (-6f32).exp2()
                } else {
                    (-3.5f32).exp2()
                };
                [lum; 3]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: w,
        height: h,
        pixels: image.pixels.to_vec(),
        positions: (0..w * h)
            .map(|i| [(i % w) as f32, (i / w) as f32])
            .collect(),
    });
    let base = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    for (name, edit) in [
        (
            "highlights-100",
            Recipe {
                highlights: -1.,
                ..base.clone()
            },
        ),
        (
            "highlights+100",
            Recipe {
                highlights: 1.,
                ..base.clone()
            },
        ),
        (
            "shadows+100",
            Recipe {
                shadows: 1.,
                ..base.clone()
            },
        ),
        (
            "shadows-100",
            Recipe {
                shadows: -1.,
                ..base.clone()
            },
        ),
        ("clarity+100", {
            let mut r = base.clone();
            r.effects.clarity = 1.;
            r
        }),
        ("highlights-100+clarity+100", {
            let mut r = base;
            r.highlights = -1.;
            r.effects.clarity = 1.;
            r
        }),
    ] {
        let params = pixel_params(source, &edit).expect("supported recipe");
        let expected = develop_samples(source, &edit, &samples, Cancel::new(&cancel), None)?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let max = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max);
        assert!(max < 1e-4, "{name}: CPU/GPU difference {max}");
    }
    Ok(())
}

/// Develop's `PreviewRenderer` shares the GPU Laplacian pyramid runner (`pyramid.rs`) for
/// Color NR, Luminance NR, and Texture (global and masked), matching both CPU previews and
/// GPU Export at 100%, keeping the GPU healthy across cancellation and oversized inputs.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn preview_renderer_uses_shared_gpu_pyramids_for_nr_and_texture_with_cpu_and_export_parity()
-> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        color::OutputSpace,
        develop::{
            ExportBackend, ExportBackendPolicy, ExportFormat, PreviewRenderer,
            gpu::{Display, Slot},
            quality::Output,
        },
        model::{
            masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
            recipe::Recipe,
        },
        rendered::ClipOverlay,
    };
    use std::sync::Arc;

    fn hash(x: u32, y: u32, c: u32) -> f32 {
        let mut v =
            x.wrapping_mul(0x9e3779b9) ^ y.wrapping_mul(0x85ebca6b) ^ c.wrapping_mul(0xc2b2ae35);
        v ^= v >> 15;
        v = v.wrapping_mul(0x2c1b3c6d);
        v ^= v >> 12;
        (v as f32 / u32::MAX as f32) * 2. - 1.
    }
    let (w, h) = (257u32, 193u32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.05, 1.0, 0.96],
        daylight_wb: [1.05, 1.0, 0.96],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = (i % w, i / w);
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            let bar = if ((x / 13) + (y / 11)) % 2 == 0 {
                0.08
            } else {
                0.0
            };
            let base = [
                (0.06 + 0.5 * fx + bar).min(0.9),
                (0.08 + 0.55 * fy + bar).min(0.9),
                (0.07 + 0.45 * (1. - fx)).min(0.9),
            ];
            std::array::from_fn(|c| {
                (base[c] + 0.02 * base[c].sqrt() * hash(x, y, c as u32 + 1)).max(0.)
            })
        })
        .collect();
    let image = CameraImage {
        width: w,
        height: h,
        recovered: Default::default(),
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = Arc::new(CameraProfile::camera_matrix_default(&image.metadata).unwrap());

    let mut gpu_preview = PreviewRenderer::with_gpu(&Default::default());
    assert!(
        gpu_preview.adapter_name().is_some(),
        "hardware GPU required: {:?}",
        gpu_preview.fallback_reason()
    );
    let mut cpu_preview = PreviewRenderer::default();

    let mut r = Recipe {
        profile: Some(profile),
        exposure: 0.2,
        shadows: 0.3,
        highlights: -0.25,
        noise_chroma: 0.45,
        noise_luma: 0.5,
        sharpening: 0.6,
        ..Default::default()
    };
    r.effects.chroma_detail = 0.6;
    r.effects.luma_detail = 0.4;
    r.effects.luma_contrast = 0.3;
    r.effects.texture = 0.55;
    r.effects.clarity = 0.25;

    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: true,
        pixels: false,
    };

    // 0. Direct stage-level parity for `Processor::denoise` and `Processor::texture_detail`.
    {
        use crate::develop::recipe::RenderedRecipe;
        let rec = crate::develop::quality::recovered(&image, Cancel::NEVER)?;
        let denoise = r.denoise_with(None).expect("NR active");
        let cpu_den = denoise.apply(&rec, Cancel::NEVER)?;
        let mut proc = super::Processor::new(&Default::default())?;
        let gpu_den = proc.denoise(
            &rec,
            denoise.chroma,
            denoise.chromatic.as_ref(),
            denoise.luminance,
            Cancel::NEVER,
        )?;
        let den_max = cpu_den
            .pixels
            .iter()
            .flatten()
            .zip(gpu_den.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(den_max <= 1e-5, "GPU vs CPU denoise max diff {den_max}");
        let cpu_tex = crate::develop::texture::TextureDetail::of(&cpu_den, 1.0, Cancel::NEVER)?;
        let gpu_tex = proc.texture_detail(&cpu_den, 1.0, Cancel::NEVER)?;
        let (iw, ih) = (cpu_den.width as usize, cpu_den.height as usize);
        let mut tex_max_ev = 0f32;
        for y in 0..ih {
            for x in 0..iw {
                let a = cpu_tex.at(x as f32, y as f32, iw, ih);
                let b = gpu_tex.at(x as f32, y as f32, iw, ih);
                for c in 0..3 {
                    tex_max_ev = tex_max_ev.max((a[c] - b[c]).abs());
                }
            }
        }
        assert!(
            tex_max_ev <= crate::develop::texture::DETAIL_STEP * 1.01,
            "GPU vs CPU texture detail max EV diff {tex_max_ev}"
        );
    }

    // 1. 100% GPU-presented preview matches CPU preview and GPU Export within <= 1/255.
    let Output::Frame(frame) =
        gpu_preview.render_to(&image, &r, 0, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("expected GPU-presented frame");
    };
    {
        let b = gpu_preview.backend();
        assert!(
            b.resident_fallback.is_none() && b.pyramid_fallback.is_none(),
            "GPU pyramid/resident path fell back: resident={:?}, pyramid={:?}",
            b.resident_fallback,
            b.pyramid_fallback
        );
    }
    let (_, _, preview_rgb8) = frame.samples.expect("samples requested");
    let cpu_full = cpu_preview.render(&image, &r, 0, None, Cancel::NEVER)?;
    let cpu_rgb8 = cpu_full.rgb8();
    let max_vs_cpu = preview_rgb8
        .iter()
        .zip(&cpu_rgb8)
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_vs_cpu <= 1,
        "GPU preview vs CPU preview max 8-bit diff {max_vs_cpu} > 1"
    );

    let export_backend = ExportBackend::new(ExportBackendPolicy::Auto);
    let exported = export_backend.render_export(
        &image,
        &r.checked()?,
        None,
        0,
        OutputSpace::Srgb,
        ExportFormat::Rgb8,
        Cancel::NEVER,
    )?;
    assert!(export_backend.status().gpu_active && export_backend.status().cpu_renders == 0);
    let max_vs_export = preview_rgb8
        .iter()
        .zip(exported.as_rgb8().unwrap())
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_vs_export <= 1,
        "GPU preview vs GPU export max 8-bit diff {max_vs_export} > 1"
    );

    // 2. Fit preview and masked Texture both match CPU and keep the GPU resident path active.
    let fit_gpu = gpu_preview.render(&image, &r, 128, None, Cancel::NEVER)?;
    let fit_cpu = cpu_preview.render(&image, &r, 128, None, Cancel::NEVER)?;
    let fit_rms = (fit_gpu
        .pixels
        .iter()
        .flatten()
        .zip(fit_cpu.pixels.iter().flatten())
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum::<f64>()
        / (fit_gpu.pixels.len() * 3) as f64)
        .sqrt();
    assert!(fit_rms <= 1e-4, "Fit GPU vs CPU RMS {fit_rms} > 1e-4");
    assert!(gpu_preview.backend().resident_fallback.is_none());

    let mut masked_tex = r.clone();
    masked_tex.effects.texture = -0.35;
    masked_tex.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.1, 0.2],
            to: [0.9, 0.8],
        })],
        adjust: LocalAdjust {
            texture: 0.6,
            ..Default::default()
        },
        ..Default::default()
    });
    let mask_gpu = gpu_preview.render(&image, &masked_tex, 0, None, Cancel::NEVER)?;
    let mask_cpu = cpu_preview.render(&image, &masked_tex, 0, None, Cancel::NEVER)?;
    let mask_rms = (mask_gpu
        .pixels
        .iter()
        .flatten()
        .zip(mask_cpu.pixels.iter().flatten())
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum::<f64>()
        / (mask_gpu.pixels.len() * 3) as f64)
        .sqrt();
    assert!(
        mask_rms <= 1e-4,
        "Masked texture GPU vs CPU RMS {mask_rms} > 1e-4"
    );
    assert!(gpu_preview.backend().resident_fallback.is_none());

    // 3a. Early cancellation leaves the GPU pyramid/resident path healthy and does not poison caches.
    let cancel = AtomicBool::new(true);
    let mut changed = r.clone();
    changed.noise_luma = 0.8;
    assert!(
        gpu_preview
            .render(&image, &changed, 0, None, Cancel::new(&cancel))
            .is_err()
    );
    assert!(
        gpu_preview.backend().resident_fallback.is_none()
            && gpu_preview.backend().pyramid_fallback.is_none()
    );
    cancel.store(false, std::sync::atomic::Ordering::Relaxed);
    let after_cancel = gpu_preview.render(&image, &changed, 0, None, Cancel::new(&cancel))?;
    let expected_after = cpu_preview.render(&image, &changed, 0, None, Cancel::NEVER)?;
    let cancel_rms = (after_cancel
        .pixels
        .iter()
        .flatten()
        .zip(expected_after.pixels.iter().flatten())
        .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
        .sum::<f64>()
        / (after_cancel.pixels.len() * 3) as f64)
        .sqrt();
    assert!(cancel_rms <= 1e-4, "Post-cancel RMS {cancel_rms} > 1e-4");
    assert!(
        gpu_preview.backend().resident_fallback.is_none()
            && gpu_preview.backend().pyramid_fallback.is_none()
    );

    // 3b. Mid-flight cancellation right after submission exercises `wait_cancellable` and
    // staging-buffer unmap on a live GPU readback, then verifies the same processor recovers.
    {
        use super::pyramid::{GpuPyramid, PyramidHost};
        use wgpu::util::DeviceExt;

        struct CancelAfterSubmitHost<'a> {
            inner: super::ProcessorHost<'a>,
            cancel: &'a AtomicBool,
        }
        impl PyramidHost for CancelAfterSubmitHost<'_> {
            type Error = anyhow::Error;
            fn device(&self) -> &wgpu::Device {
                self.inner.device()
            }
            fn submit(&self, encoder: wgpu::CommandEncoder) -> wgpu::SubmissionIndex {
                let sub = self.inner.submit(encoder);
                self.cancel
                    .store(true, std::sync::atomic::Ordering::Relaxed);
                sub
            }
            fn wait(&self, submission: wgpu::SubmissionIndex, cancel: Cancel<'_>) -> Result<()> {
                self.inner.wait(submission, cancel)
            }
            fn cancelled(&self) -> Self::Error {
                self.inner.cancelled()
            }
            fn readback_error(&self, message: String) -> Self::Error {
                self.inner.readback_error(message)
            }
            fn exceeds_limits(&self, message: String) -> Self::Error {
                self.inner.exceeds_limits(message)
            }
        }

        let mid_cancel = AtomicBool::new(false);
        let proc = gpu_preview.gpu().expect("GPU processor active");
        let runner = GpuPyramid::new(&proc.device);
        let photo = proc
            .device
            .create_buffer_init(&wgpu::util::BufferInitDescriptor {
                label: Some("Mid-flight cancel test photo"),
                contents: bytemuck::cast_slice(&image.pixels),
                usage: wgpu::BufferUsages::STORAGE,
            });
        let host = CancelAfterSubmitHost {
            inner: super::ProcessorHost {
                device: &proc.device,
                queue: &proc.queue,
                shared_with_surface: proc.shared_with_surface,
            },
            cancel: &mid_cancel,
        };
        let err = runner
            .compute_texture_detail(
                &host,
                &photo,
                image.width,
                image.height,
                0,
                Cancel::new(&mid_cancel),
            )
            .err()
            .expect("mid-flight cancel after submit must abort readback");
        assert!(
            err.to_string().contains("Render superseded"),
            "unexpected error after mid-flight cancel: {err}"
        );
        // Subsequent full render on the same `PreviewRenderer` / device still matches CPU.
        let mut r_after = changed.clone();
        r_after.effects.texture = -0.25;
        let recovered_gpu = gpu_preview.render(&image, &r_after, 0, None, Cancel::NEVER)?;
        let recovered_cpu = cpu_preview.render(&image, &r_after, 0, None, Cancel::NEVER)?;
        let rec_rms = (recovered_gpu
            .pixels
            .iter()
            .flatten()
            .zip(recovered_cpu.pixels.iter().flatten())
            .map(|(&a, &b)| (f64::from(a) - f64::from(b)).powi(2))
            .sum::<f64>()
            / (recovered_gpu.pixels.len() * 3) as f64)
            .sqrt();
        assert!(
            rec_rms <= 1e-4,
            "Post mid-flight cancel RMS {rec_rms} > 1e-4"
        );
        assert!(
            gpu_preview.backend().resident_fallback.is_none()
                && gpu_preview.backend().pyramid_fallback.is_none()
        );
    }

    // 4. Empty and oversized workgroup dimensions fail `fits_pyramid` cleanly without disabling GPU.
    let empty_im = CameraImage {
        width: 0,
        height: 0,
        pixels: Default::default(),
        ..image.clone()
    };
    let gpu_proc = gpu_preview.gpu().unwrap();
    assert!(!gpu_proc.fits_pyramid(&empty_im));
    let max_wg = gpu_proc
        .device
        .limits()
        .max_compute_workgroups_per_dimension;
    let oversized_im = CameraImage {
        width: max_wg.saturating_mul(16).saturating_add(1),
        height: 1,
        pixels: vec![[0.2; 3]; 1].into(),
        ..image.clone()
    };
    assert!(!gpu_proc.fits_pyramid(&oversized_im));
    assert!(
        gpu_preview.backend().resident_fallback.is_none()
            && gpu_preview.backend().pyramid_fallback.is_none()
    );
    Ok(())
}

/// SDR rendered-file S3 tone controls (default identity, Dehaze ±, Clarity ±, Highlights ±,
/// Shadows ±, and Shadows+Highlights) must match between CPU and GPU within 1e-4, and default
/// settings must round-trip the rendered pixels within ±1/255.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn rendered_s3_tone_controls_match_cpu_and_preserve_default_identity() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        develop::pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
    };
    use std::sync::Arc;
    let (w, h) = (160u32, 120u32);
    let metadata = Metadata {
        width: w,
        height: h,
        source: crate::camera_data::Source::Rendered,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        ..Default::default()
    };
    // Synthetic linear sRGB rendered image (hazy bright sky on top, dark textured foreground below)
    // converted to linear ProPhoto and inverted via `scene_from_rendered`, as `photo::open_source` does.
    let orig_srgb_lin: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let (x, y) = ((i % w) as f32 / w as f32, (i / w) as f32 / h as f32);
            if y < 0.45 {
                [0.65 + 0.25 * x, 0.70 + 0.20 * x, 0.80 + 0.15 * x]
            } else {
                let tex = if ((i % w) / 3 + (i / w) / 3) % 2 == 0 {
                    1.2
                } else {
                    0.8
                };
                [
                    (0.03 + 0.20 * x) * tex,
                    (0.04 + 0.18 * x) * tex,
                    (0.03 + 0.14 * x) * tex,
                ]
            }
        })
        .collect();
    let scene_pixels: Vec<[f32; 3]> = orig_srgb_lin
        .iter()
        .map(|&p| {
            let pro = crate::color::mul(crate::camera_profiles::RGB_TO_PRO, p);
            crate::develop::rendered::scene_from_rendered(pro)
        })
        .collect();
    let image = CameraImage {
        width: w,
        height: h,
        pixels: scene_pixels.into(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: w,
        height: h,
        pixels: image.pixels.to_vec(),
        positions: (0..w * h)
            .map(|i| [(i % w) as f32, (i / w) as f32])
            .collect(),
    });
    let base = Recipe::for_rendered(&metadata);
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);

    let cases: [(&str, Recipe); 10] = [
        ("default", base.clone()),
        ("dehaze+75", {
            let mut r = base.clone();
            r.effects.dehaze = 0.75;
            r
        }),
        ("dehaze+100", {
            let mut r = base.clone();
            r.effects.dehaze = 1.;
            r
        }),
        ("dehaze-75", {
            let mut r = base.clone();
            r.effects.dehaze = -0.75;
            r
        }),
        ("clarity+100", {
            let mut r = base.clone();
            r.effects.clarity = 1.;
            r
        }),
        ("clarity-100", {
            let mut r = base.clone();
            r.effects.clarity = -1.;
            r
        }),
        (
            "highlights-100",
            Recipe {
                highlights: -1.,
                ..base.clone()
            },
        ),
        (
            "highlights+100",
            Recipe {
                highlights: 1.,
                ..base.clone()
            },
        ),
        (
            "shadows+100",
            Recipe {
                shadows: 1.,
                ..base.clone()
            },
        ),
        (
            "s+100_h-100",
            Recipe {
                shadows: 1.,
                highlights: -1.,
                ..base
            },
        ),
    ];

    for (name, edit) in cases {
        let params = pixel_params(source, &edit).expect("supported rendered recipe");
        let expected = develop_samples(source, &edit, &samples, Cancel::new(&cancel), None)?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let max = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0., f32::max);
        assert!(max < 1e-4, "rendered {name}: CPU/GPU difference {max}");
        if name == "default" {
            // Verify default identity against the original rendered sRGB values within ±1/255
            // (`develop_samples` outputs sRGB-encoded values in `[0, 1]`).
            let max_id = expected
                .pixels
                .iter()
                .zip(&orig_srgb_lin)
                .flat_map(|(out_srgb, orig_lin)| {
                    (0..3).map(move |c| {
                        (out_srgb[c] - crate::color::srgb_encode(orig_lin[c].clamp(0., 1.))).abs()
                    })
                })
                .fold(0f32, f32::max);
            assert!(
                max_id <= 1. / 255.,
                "rendered default identity drifted: {max_id}"
            );
        }
    }
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_rendered_exposure_matches_cpu_and_identity() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata, Source as ImageSource},
        develop::{
            pipeline::{Samples, Source, develop_samples, pixel_params},
            rendered,
        },
    };
    use rawmakase_model::camera_profiles::RGB_TO_PRO;
    use std::sync::Arc;
    let patches: Vec<[u8; 3]> = [
        [0, 0, 0],
        [48, 48, 48],
        [128, 128, 128],
        [240, 240, 240],
        [255, 255, 255],
        [143, 1, 0],
        [206, 0, 0],
        [255, 0, 0],
        [0, 143, 1],
        [0, 255, 0],
        [0, 0, 142],
        [0, 0, 255],
        [144, 143, 0],
        [0, 143, 143],
        [143, 0, 142],
        [216, 108, 0],
        [65, 0, 128],
        [255, 250, 240],
    ]
    .to_vec();
    let decode = |v: u8| crate::color::srgb_decode(f32::from(v) / 255.);
    let w = patches.len() as u32;
    let image = rendered::to_scene(CameraImage {
        width: w,
        height: 1,
        pixels: patches
            .iter()
            .map(|p| crate::color::mul(RGB_TO_PRO, p.map(decode)))
            .collect(),
        metadata: Metadata {
            width: w,
            height: 1,
            source: ImageSource::Rendered,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let samples = Arc::new(Samples {
        width: w,
        height: 1,
        pixels: image.pixels.to_vec(),
        positions: (0..w).map(|x| [x as f32, 0.]).collect(),
    });
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    for exposure in [-1., 0., 1., 2., 3.] {
        let recipe = Recipe {
            exposure,
            ..Recipe::for_rendered(&image.metadata)
        };
        let params = pixel_params::pixel_params(source, &recipe).expect("supported");
        assert_eq!(params.get(pixel_params::slot::RENDERED_TONE), &[1.]);
        let cpu = develop_samples(source, &recipe, &samples, Cancel::new(&cancel), None)?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let max_diff = actual
            .pixels
            .iter()
            .flatten()
            .zip(cpu.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "Rendered Exposure {exposure}: CPU/GPU max diff {max_diff}"
        );
        if exposure == 0. {
            for (i, want) in patches.iter().enumerate() {
                let got_gpu = actual.pixels[i].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
                let got_cpu = cpu.pixels[i].map(|v| (v.clamp(0., 1.) * 255.).round() as u8);
                for c in 0..3 {
                    assert!(
                        got_gpu[c].abs_diff(want[c]) <= 1 && got_cpu[c].abs_diff(want[c]) <= 1,
                        "Default identity patch {i} ({want:?}): cpu={got_cpu:?} gpu={got_gpu:?}"
                    );
                }
            }
        }
    }
    Ok(())
}

/// Reads `len` bytes back from a GPU buffer with `COPY_SRC`.
fn read_buffer(gpu: &Processor, buffer: &wgpu::Buffer, len: usize) -> Result<Vec<u8>> {
    let staging = gpu.device.create_buffer(&wgpu::BufferDescriptor {
        label: Some("Test readback"),
        size: (len as u64).max(16),
        usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
        mapped_at_creation: false,
    });
    let mut encoder = gpu.device.create_command_encoder(&Default::default());
    if len > 0 {
        encoder.copy_buffer_to_buffer(buffer, 0, &staging, 0, len as u64);
    }
    gpu.queue.submit([encoder.finish()]);
    staging.slice(..).map_async(wgpu::MapMode::Read, |_| {});
    gpu.device.poll(wgpu::PollType::wait_indefinitely())?;
    let bytes = staging.slice(..len as u64).get_mapped_range()?;
    let out = bytes.to_vec();
    drop(bytes);
    staging.unmap();
    Ok(out)
}

/// Sliced buffer and pixel uploads write identical bytes across slice boundaries for
/// both owned and patched pixel storage, handle empty and single-slice inputs, and
/// reject misaligned lengths.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn sliced_uploads_match_exact_bytes_and_pixels_across_slice_boundaries() -> Result<()> {
    use crate::camera_data::Pixels;

    let gpu = Processor::new(&Default::default())?;
    let usage = wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC;

    // Multi-slice raw byte upload whose length is not a multiple of the slice size.
    let bytes: Vec<u8> = (0u32..53)
        .flat_map(|i| (i.wrapping_mul(0x9e37_79b9)).to_le_bytes())
        .collect();
    let multi = gpu.upload_buffer_sliced("multi bytes", &bytes, usage, 64, Cancel::NEVER)?;
    assert_eq!(read_buffer(&gpu, &multi, bytes.len())?, bytes);

    // Single-slice byte upload (flushed when the readback copy submits).
    let single = gpu.upload_buffer_sliced("single bytes", &bytes, usage, 512, Cancel::NEVER)?;
    assert_eq!(read_buffer(&gpu, &single, bytes.len())?, bytes);

    // Empty byte upload and invalid alignments/slice sizes.
    let empty = gpu.upload_buffer_sliced("empty bytes", &[], usage, 64, Cancel::NEVER)?;
    assert_eq!(empty.size(), 16);
    assert!(
        gpu.upload_buffer_sliced("unaligned", &[1, 2, 3], usage, 64, Cancel::NEVER)
            .is_err()
    );
    assert!(
        gpu.upload_buffer_sliced("zero slice", &bytes, usage, 0, Cancel::NEVER)
            .is_err()
    );

    // Owned pixel upload across multiple slices (237 pixels, 64 pixels per slice).
    let base: Vec<[f32; 3]> = (0..237)
        .map(|i| [i as f32 * 0.25, (i as f32).sin(), -0.5 + i as f32 * 0.01])
        .collect();
    let own_pixels = Pixels::from(base.clone());
    let own_buf = gpu.upload_pixels_sliced("own pixels", &own_pixels, usage, 64, Cancel::NEVER)?;
    let own_read = read_buffer(&gpu, &own_buf, base.len() * 12)?;
    assert_eq!(own_read, bytemuck::cast_slice::<[f32; 3], u8>(&base));

    // Patched pixel upload across slice boundaries (Pixels::pair keeps a Patch).
    // Slice 128..192 has no changes so Pixels::range exercises both the Borrowed
    // and Owned paths, and `shares_buffer` verifies `whole` was never materialized.
    let mut modified = base.clone();
    let changes: Vec<(usize, [f32; 3])> = [0, 1, 63, 64, 65, 127, 236]
        .into_iter()
        .map(|i| {
            let v = [10.0 + i as f32, -2.5, 0.125 * i as f32];
            modified[i] = v;
            (i, v)
        })
        .collect();
    let (patched, shared_base) = Pixels::pair(base, changes).expect("valid patch pair");
    assert!(patched.shares_buffer(&shared_base));
    let patch_buf = gpu.upload_pixels_sliced("patch pixels", &patched, usage, 64, Cancel::NEVER)?;
    assert!(
        patched.shares_buffer(&shared_base),
        "sliced upload must not materialize Pixels::Patch::whole"
    );
    let patch_read = read_buffer(&gpu, &patch_buf, modified.len() * 12)?;
    assert_eq!(patch_read, bytemuck::cast_slice::<[f32; 3], u8>(&modified));

    // Empty pixel upload.
    let empty_px = gpu.upload_pixels_sliced(
        "empty pixels",
        &Pixels::from(Vec::new()),
        usage,
        64,
        Cancel::NEVER,
    )?;
    assert_eq!(empty_px.size(), 16);
    Ok(())
}

/// Lifecycle checks for sliced uploads and prompt GPU release: cancellation leaves the
/// device usable, `forget_resident` prunes unreachable kept color entries, dropping a
/// `Processor` on a shared device succeeds without affecting subsequent processors, and
/// releasing or unwinding after device destruction never panics.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)]
fn sliced_upload_cancellation_and_prompt_release_lifecycle() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata, Pixels},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
    };
    use std::sync::Arc;

    let (device, queue, info) = open(&Default::default(), "Test shared device")?;
    let gpu = Processor::with_device(device.clone(), queue.clone(), &info)?;

    // Pre-cancelled uploads report Cancelled without poisoning the shared device.
    let cancelled = AtomicBool::new(true);
    let err = gpu
        .upload_buffer_sliced(
            "cancelled bytes",
            &[0u8; 256],
            wgpu::BufferUsages::STORAGE,
            64,
            Cancel::new(&cancelled),
        )
        .unwrap_err();
    assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
    let err = gpu
        .upload_pixels_sliced(
            "cancelled pixels",
            &Pixels::from(vec![[0.5; 3]; 128]),
            wgpu::BufferUsages::STORAGE,
            64,
            Cancel::new(&cancelled),
        )
        .unwrap_err();
    assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
    // Mid-upload cancellation after the first slice submits must drop the partial
    // buffer, poll cleanly, return Cancelled, and leave the device usable.
    let mid_cancel = AtomicBool::new(false);
    let bytes = vec![7u8; 256];
    let mut slices_written = 0usize;
    let err = gpu
        .upload_sliced(
            "mid-cancelled bytes",
            bytes.len(),
            64,
            wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
            Cancel::new(&mid_cancel),
            |queue, buffer, start, end| {
                queue.write_buffer(buffer, start as u64, &bytes[start..end]);
                slices_written += 1;
                if slices_written == 1 {
                    mid_cancel.store(true, Ordering::Relaxed);
                }
            },
        )
        .unwrap_err();
    assert_eq!(slices_written, 1);
    assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
    // A subsequent upload on the same Processor succeeds with exact bytes.
    let ok_buf = gpu.upload_buffer_sliced(
        "after cancel",
        &bytes,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        64,
        Cancel::NEVER,
    )?;
    assert_eq!(read_buffer(&gpu, &ok_buf, bytes.len())?, bytes);
    drop(ok_buf);
    drop(gpu);

    // Render Fit + 100% on a shared-device PreviewRenderer so resident photo, parked
    // photo, samples, and kept color buffers are all populated.
    let (w, h) = (160, 120);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let photo = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = ((i % w) as f32, (i / w) as f32);
                let v = 0.25 + 0.2 * (x * 0.13).sin() * (y * 0.11).cos();
                [v * 1.2, v, v * 0.85]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = CameraProfile::camera_matrix_default(&metadata)
        .unwrap()
        .with_test_tables();
    let mut recipe = Recipe {
        profile: Some(Arc::new(profile)),
        contrast: 0.2,
        ..Default::default()
    };
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };

    let mut renderer = PreviewRenderer::with_processor(Processor::with_device(
        device.clone(),
        queue.clone(),
        &info,
    ));
    // Two renders at Fit and two at 100% so `kept` entries are populated for both.
    for exposure in [0.0, 0.3] {
        recipe.exposure = exposure;
        let Output::Frame(_) =
            renderer.render_to(&photo, &recipe, 80, None, Cancel::NEVER, Some(&display))?
        else {
            panic!("Fit failed: {:?}", renderer.fallback_reason());
        };
        let Output::Frame(_) = renderer.render_to(
            &photo,
            &recipe,
            0,
            Some([0, 0, 80, 60]),
            Cancel::NEVER,
            Some(&display),
        )?
        else {
            panic!("100% failed: {:?}", renderer.fallback_reason());
        };
    }

    // Forgetting the current photo drops its samples and prunes its unreachable `kept` entry.
    let current = renderer
        .gpu()
        .unwrap()
        .resident
        .as_ref()
        .unwrap()
        .photo
        .as_ref()
        .unwrap()
        .0
        .clone();
    let kept_before = renderer.gpu().unwrap().kept.len();
    assert!(kept_before >= 2);
    renderer
        .backend()
        .gpu
        .as_mut()
        .unwrap()
        .forget_resident(&current);
    assert!(
        renderer
            .gpu()
            .unwrap()
            .resident
            .as_ref()
            .unwrap()
            .photo
            .is_none()
    );
    assert!(renderer.gpu().unwrap().kept.len() < kept_before);

    // Dropping the renderer polls and releases while the shared device stays usable.
    drop(renderer);

    // A cancelled resident photo upload parks the previous image without evicting it on
    // retry, so switching back reuses its original device buffer.
    let mut reuse_gpu = Processor::with_device(device.clone(), queue.clone(), &info)?;
    let img_a = Arc::new(photo.clone());
    let img_b = Arc::new(photo.clone());
    let buf_a = reuse_gpu.photo(&img_a, Cancel::NEVER)?;
    let err = reuse_gpu
        .photo(&img_b, Cancel::new(&cancelled))
        .unwrap_err();
    assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
    assert!(reuse_gpu.resident.as_ref().unwrap().photo.is_none());
    let (parked_img, parked_buf) = reuse_gpu
        .resident
        .as_ref()
        .unwrap()
        .parked_photo()
        .expect("previous photo must remain parked after cancelled upload");
    assert!(parked_img.is_cpu(&img_a));
    assert_eq!(*parked_buf, buf_a);
    // Retrying img_b uploads it while keeping img_a parked with the same buffer.
    let _buf_b = reuse_gpu.photo(&img_b, Cancel::NEVER)?;
    let (parked_img, parked_buf) = reuse_gpu
        .resident
        .as_ref()
        .unwrap()
        .parked_photo()
        .expect("parked photo must survive retry of cancelled upload");
    assert!(parked_img.is_cpu(&img_a));
    assert_eq!(*parked_buf, buf_a);
    // Switching back to img_a hits the parked buffer without re-uploading.
    assert_eq!(reuse_gpu.photo(&img_a, Cancel::NEVER)?, buf_a);
    // Cycling through a third image (e.g. level 0 + Fit histogram + reduced draft)
    // keeps all three resident without evicting and re-uploading the first.
    let img_c = Arc::new(photo.clone());
    let buf_b = reuse_gpu.photo(&img_b, Cancel::NEVER)?;
    let buf_c = reuse_gpu.photo(&img_c, Cancel::NEVER)?;
    assert_eq!(reuse_gpu.photo(&img_a, Cancel::NEVER)?, buf_a);
    assert_eq!(reuse_gpu.photo(&img_b, Cancel::NEVER)?, buf_b);
    assert_eq!(reuse_gpu.photo(&img_c, Cancel::NEVER)?, buf_c);
    // Dropping a Processor while reconfiguring_surface() is held on the same thread
    // must not deadlock on SURFACE.
    {
        let _reconfiguring = reconfiguring_surface();
        drop(reuse_gpu);
    }

    let mut second = PreviewRenderer::with_processor(Processor::with_device(device, queue, &info));
    let Output::Frame(_) =
        second.render_to(&photo, &recipe, 80, None, Cancel::NEVER, Some(&display))?
    else {
        panic!(
            "Second renderer on shared device failed: {:?}",
            second.fallback_reason()
        );
    };
    drop(second);

    // Dropping, polling, or unwinding a Processor after its device is destroyed must never panic.
    let (dev2, queue2, info2) = open(&Default::default(), "Test destroyed device")?;
    let mut doomed = Processor::with_device(dev2.clone(), queue2, &info2)?;
    let _buf = doomed.upload_pixels_sliced(
        "doomed",
        &Pixels::from(vec![[0.25; 3]; 128]),
        wgpu::BufferUsages::STORAGE,
        64,
        Cancel::NEVER,
    )?;
    dev2.destroy();
    doomed.forget_gone();
    doomed.poll_release();
    drop(doomed);

    let (dev3, queue3, info3) = open(&Default::default(), "Test unwind device")?;
    let doomed_unwind = Processor::with_device(dev3.clone(), queue3, &info3)?;
    dev3.destroy();
    let unwound = std::panic::catch_unwind(std::panic::AssertUnwindSafe(move || {
        let _hold = doomed_unwind;
        panic!("simulated render panic");
    }));
    assert!(unwound.is_err());
    Ok(())
}

/// GPU 2×2 `halve_rgb` pyramid halving matches CPU `Pyramid::level_for` across odd
/// dimensions, signed negative pixels, and multiple steps; bounded sliced `readback_photo`
/// reproduces exact pixels across multiple 12 MiB readback slices.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_halve_rgb_and_sliced_readback_match_cpu() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use std::sync::Arc;
    let mut gpu = Processor::new(&Default::default())?;
    let (w, h) = (515u32, 387u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let fy = y as f32 / h as f32;
            // Include signed below-black noise, midtones, and bright highlights.
            let sign = if (x + y) % 3 == 0 { -1. } else { 1. };
            pixels.push([
                sign * 0.04 + 0.35 * (fx * 17.0).sin().abs(),
                if (x * 7 + y * 5) % 11 == 0 {
                    -0.025
                } else {
                    0.2 + 0.6 * fy
                },
                0.15 + 1.4 * fx * fy - 0.03 * ((x ^ y) % 5) as f32,
            ]);
        }
    }
    let photo = Arc::new(CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: Metadata {
            width: w,
            height: h,
            wb: [2.0, 1.0, 1.8],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let mut cpu_pyramid = crate::develop::pyramid::Pyramid::new(&photo);

    let gpu_buf = gpu.upload_pixels(
        "Odd halve test photo",
        &photo.pixels,
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        Cancel::NEVER,
    )?;
    for (steps, needed) in [(1usize, 258.0f32), (2, 129.0), (3, 65.0)] {
        let cpu_level = cpu_pyramid.level_for(&photo, needed);
        let (lw, lh, gpu_pixels) = gpu.scoped_pyramid(|gpu| {
            let device = &gpu.device;
            let runner = gpu
                .pyramid
                .get_or_insert_with(|| super::pyramid::GpuPyramid::new(device));
            let host = super::ProcessorHost {
                device,
                queue: &gpu.queue,
                shared_with_surface: gpu.shared_with_surface,
            };
            let (lw, lh, level_buf) =
                runner.halve_to_level(&host, &gpu_buf, w, h, steps, Cancel::NEVER)?;
            let out = super::pyramid::GpuPyramid::readback_photo(
                &host,
                &level_buf,
                lw,
                lh,
                Cancel::NEVER,
            )?;
            Ok((lw, lh, out))
        })?;
        assert_eq!(
            (lw, lh),
            (cpu_level.width, cpu_level.height),
            "steps={steps}"
        );
        let mut max_diff = 0f32;
        for (a, b) in gpu_pixels.iter().zip(cpu_level.pixels.iter()) {
            for c in 0..3 {
                max_diff = max_diff.max((a[c] - b[c]).abs());
            }
        }
        assert!(
            max_diff <= 1e-6,
            "steps={steps} GPU halve_rgb diverged from CPU Pyramid by {max_diff}"
        );
    }

    // Multi-slice readback_photo (> 1,048,576 pixels = > 12 MiB) matches uploaded pixels
    // bit-for-bit across slice boundaries and the partial tail slice.
    let (big_w, big_h) = (1025u32, 1025u32);
    let big_pixels: Vec<[f32; 3]> = (0..big_w * big_h)
        .map(|i| {
            let a = (i % 997) as f32 * 0.001;
            let b = ((i / 997) % 991) as f32 * 0.001;
            [a, b, a - b]
        })
        .collect();
    let big_buf = gpu.upload_pixels(
        "Multi-slice readback photo",
        &crate::camera_data::Pixels::from(big_pixels.clone()),
        wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_SRC,
        Cancel::NEVER,
    )?;
    let read_back = gpu.scoped_pyramid(|gpu| {
        let host = super::ProcessorHost {
            device: &gpu.device,
            queue: &gpu.queue,
            shared_with_surface: gpu.shared_with_surface,
        };
        super::pyramid::GpuPyramid::readback_photo(&host, &big_buf, big_w, big_h, Cancel::NEVER)
    })?;
    assert_eq!(read_back, big_pixels);

    // Direct parity of the new GPU-only pipeline (GPU chroma+luma NR -> GPU halve_rgb +
    // GPU denoised_measurement) against the old path (GPU chroma+luma NR -> readback ->
    // CPU Pyramid::level_for + CPU measurement_source).
    let nr_recipe = Recipe {
        noise_chroma: 0.35,
        noise_luma: 0.25,
        ..Default::default()
    };
    let denoise = crate::develop::recipe::RenderedRecipe::denoise_with(&nr_recipe, None).unwrap();
    let tag = gpu.ensure_denoised_resident(&photo, &denoise, Cancel::NEVER)?;
    let gpu_lvl = gpu
        .denoised_level(&photo, &tag, 2, false, Cancel::NEVER)?
        .expect("GPU denoised level must be built");
    let gpu_meas = gpu
        .denoised_measurement(&photo, &tag, true, Cancel::NEVER)?
        .expect("GPU denoised measurement must be built");
    let cpu_denoised = gpu
        .readback_denoised(&photo, &denoise, false, false, Cancel::NEVER)?
        .expect("GPU denoised buffer must read back");
    let mut old_pyr = crate::develop::pyramid::Pyramid::new(&cpu_denoised);
    let old_lvl = old_pyr.level_for(&cpu_denoised, 129.0);
    let old_meas = crate::develop::pipeline::measurement_source(
        cpu_denoised.as_ref().into(),
        crate::develop::local_tone::MAP_EDGE,
        true,
    );
    assert_eq!(
        (gpu_lvl.width, gpu_lvl.height),
        (old_lvl.width, old_lvl.height)
    );
    let lvl_max_diff = gpu_lvl
        .pixels
        .iter()
        .flatten()
        .zip(old_lvl.pixels.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        lvl_max_diff <= 1e-6,
        "GPU halve_rgb vs old readback+CPU Pyramid diverged by {lvl_max_diff}"
    );
    assert_eq!(
        (gpu_meas.width, gpu_meas.height),
        (old_meas.width, old_meas.height)
    );
    let meas_max_diff = gpu_meas
        .pixels
        .iter()
        .flatten()
        .zip(old_meas.pixels.iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        meas_max_diff <= 1e-5,
        "GPU box_reduce vs old readback+CPU measurement_source diverged by {meas_max_diff}"
    );
    Ok(())
}

/// GPU-only noise reduction keeps the full-resolution denoised result on the GPU without
/// materializing a CPU copy for Fit, 100%, drag preview, Fit<->100% switches, and
/// `display: None` Fit histogram renders; lazily materializes CPU pixels (with CPU parity)
/// on retouching, Texture, Auto Mask, range masks, per-mask detail/finish, and unsupported
/// or headless 100% paths; and releases buffers cleanly on NR changes, photo drop, and
/// pyramid/resident fallback.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_only_denoise_lifecycle_parity_and_lazy_cpu_materialization() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
        model::{
            masks::{BrushStroke, LocalAdjust, MaskComponent, MaskGroup, MaskShape},
            retouch::{RetouchMode, RetouchOp, RetouchShape},
        },
    };
    use std::sync::Arc;
    let (device, queue, info) = open(&Default::default(), "GPU-only denoise lifecycle test")?;
    let (w, h) = (320u32, 240u32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1.0, 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.524],
        ],
        ..Default::default()
    };
    let make_photo = |seed: u32| -> CameraImage {
        let mut pixels = Vec::with_capacity((w * h) as usize);
        for y in 0..h {
            for x in 0..w {
                let fx = x as f32 / w as f32;
                let fy = y as f32 / h as f32;
                let hval = x
                    .wrapping_mul(374761393)
                    .wrapping_add(y.wrapping_mul(668265263))
                    .wrapping_add(seed.wrapping_mul(2246822519));
                let noise = ((hval ^ (hval >> 13)) & 0xff) as f32 / 255.0 - 0.5;
                let base = 0.18 + 0.45 * (fx * 6.0).sin().abs() * (fy * 5.0).cos().abs();
                pixels.push([
                    base * 1.15 + noise * 0.08,
                    base + noise * 0.04,
                    base * 0.85 - noise * 0.09,
                ]);
            }
        }
        CameraImage {
            width: w,
            height: h,
            pixels: pixels.into(),
            metadata: metadata.clone(),
            recovered: Default::default(),
            fast: false,
            scale_factor: 1.,
            scale_clipped: 0,
            hdr: Default::default(),
            infrared: Default::default(),
        }
    };
    let profile = Arc::new(
        CameraProfile::camera_matrix_default(&metadata)
            .unwrap()
            .with_test_tables(),
    );
    let base_recipe = || {
        let mut r = Recipe {
            profile: Some(profile.clone()),
            exposure: 0.25,
            contrast: 0.15,
            shadows: 0.3,
            highlights: -0.25,
            sharpening: 0.4,
            noise_chroma: 0.35,
            noise_luma: 0.25,
            ..Default::default()
        };
        r.effects.clarity = 0.2;
        r
    };
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let region_100 = [32, 24, 160, 120];
    let to_u8 = |rendered: &crate::rendered::Rendered| -> Vec<u8> {
        rendered
            .pixels
            .iter()
            .flat_map(|p| {
                [
                    (p[0].clamp(0., 1.) * 255.).round() as u8,
                    (p[1].clamp(0., 1.) * 255.).round() as u8,
                    (p[2].clamp(0., 1.) * 255.).round() as u8,
                ]
            })
            .collect()
    };
    let assert_frame_matches_cpu =
        |gpu: &Processor, frame: &super::Frame, cpu: &crate::rendered::Rendered, label: &str| {
            let gpu_rgba = read_texture(gpu, frame.texture.texture()).unwrap();
            let cpu_rgba = to_u8(cpu);
            assert_eq!(gpu_rgba.len(), cpu_rgba.len(), "{label}: size mismatch");
            let max_diff = gpu_rgba
                .iter()
                .zip(&cpu_rgba)
                .map(|(a, b)| a.abs_diff(*b))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 2,
                "{label}: GPU frame diverged from CPU reference by {max_diff}/255"
            );
        };
    let assert_pixels_match_cpu =
        |actual: &crate::rendered::Rendered, expected: &crate::rendered::Rendered, label: &str| {
            let a = to_u8(actual);
            let b = to_u8(expected);
            assert_eq!(a.len(), b.len(), "{label}: size mismatch");
            let max_diff = a
                .iter()
                .zip(&b)
                .map(|(x, y)| x.abs_diff(*y))
                .max()
                .unwrap_or(0);
            assert!(
                max_diff <= 2,
                "{label}: rendered pixels diverged from CPU reference by {max_diff}/255"
            );
        };

    let new_renderer = || {
        PreviewRenderer::with_processor(Processor::with_device(
            device.clone(),
            queue.clone(),
            &info,
        ))
    };

    // 1. Fit, 100%, 100% drag preview, Fit<->100% switch, and display: None Fit histogram
    //    all stay GPU-only (never materializing a CPU denoised copy) and match CPU parity.
    let photo = make_photo(1);
    let mut recipe = base_recipe();
    let mut cpu = PreviewRenderer::default();
    let mut gpu = new_renderer();

    let cpu_fit = cpu.render(&photo, &recipe, 120, None, Cancel::NEVER)?;
    let Output::Frame(f_fit) =
        gpu.render_to(&photo, &recipe, 120, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("Fit failed: {:?}", gpu.fallback_reason());
    };
    assert!(
        !gpu.has_cpu_denoised(),
        "Fit must not materialize CPU denoise"
    );
    assert!(gpu.gpu().unwrap().denoised.is_some());
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_fit, &cpu_fit, "Fit 1");

    let cpu_100 = cpu.render(&photo, &recipe, 0, Some(region_100), Cancel::NEVER)?;
    let Output::Frame(f_100) = gpu.render_to(
        &photo,
        &recipe,
        0,
        Some(region_100),
        Cancel::NEVER,
        Some(&display),
    )?
    else {
        panic!("100% failed: {:?}", gpu.fallback_reason());
    };
    assert!(
        !gpu.has_cpu_denoised(),
        "100% must not materialize CPU denoise"
    );
    let denoised_buf = gpu.gpu().unwrap().denoised.as_ref().unwrap().buffer.clone();
    let resident_buf = gpu
        .gpu()
        .unwrap()
        .resident
        .as_ref()
        .unwrap()
        .photo
        .as_ref()
        .unwrap()
        .1
        .clone();
    assert_eq!(
        denoised_buf, resident_buf,
        "100% resident path must bind the existing GPU denoised buffer directly"
    );
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_100, &cpu_100, "100% 1");

    // 100% drag preview also stays GPU-only.
    let cpu_drag = cpu.render_region_preview(&photo, &recipe, region_100, Cancel::NEVER)?;
    let Output::Frame(f_drag) =
        gpu.render_region_preview_to(&photo, &recipe, region_100, Cancel::NEVER, Some(&display))?
    else {
        panic!("100% drag preview failed: {:?}", gpu.fallback_reason());
    };
    assert!(!gpu.has_cpu_denoised());
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_drag, &cpu_drag, "100% drag preview");

    // Switching Fit <-> 100% keeps GPU denoised buffer and matches CPU.
    let Output::Frame(f_fit2) =
        gpu.render_to(&photo, &recipe, 120, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("Fit 2 failed");
    };
    assert!(!gpu.has_cpu_denoised());
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_fit2, &cpu_fit, "Fit 2");
    let Output::Frame(f_100_2) = gpu.render_to(
        &photo,
        &recipe,
        0,
        Some(region_100),
        Cancel::NEVER,
        Some(&display),
    )?
    else {
        panic!("100% 2 failed");
    };
    assert!(!gpu.has_cpu_denoised());
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_100_2, &cpu_100, "100% 2");

    // Desktop whole_histogram calls `render` (display: None) at Fit: must STILL stay GPU-only.
    let hist_fit = gpu.render(&photo, &recipe, 120, None, Cancel::NEVER)?;
    assert!(
        !gpu.has_cpu_denoised(),
        "display: None Fit histogram render must not materialize full-res CPU denoise"
    );
    assert_pixels_match_cpu(&hist_fit, &cpu_fit, "display: None Fit histogram");

    // `k == 0` Fit (`max_edge > long_edge / 2`, as on a 4K/5K display) renders straight
    // from `render_resident_gpu_level` without materializing CPU pixels.
    let cpu_fit_k0 = cpu.render(&photo, &recipe, 240, None, Cancel::NEVER)?;
    let Output::Frame(f_fit_k0) =
        gpu.render_to(&photo, &recipe, 240, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("k == 0 Fit failed");
    };
    assert!(!gpu.has_cpu_denoised(), "k == 0 Fit must stay GPU-only");
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_fit_k0, &cpu_fit_k0, "k == 0 Fit");

    // Only `photo` holds a strong reference to `recovered`.
    let recovered_weak = Arc::downgrade(photo.recovered.get().unwrap());
    assert_eq!(recovered_weak.strong_count(), 1);

    // 2. Changing NR replaces the old GPU denoised buffer cleanly.
    let old_tag = gpu.gpu().unwrap().denoised_tag().unwrap();
    recipe.noise_luma = 0.45;
    let cpu_nr2 = cpu.render(&photo, &recipe, 0, Some(region_100), Cancel::NEVER)?;
    let Output::Frame(f_nr2) = gpu.render_to(
        &photo,
        &recipe,
        0,
        Some(region_100),
        Cancel::NEVER,
        Some(&display),
    )?
    else {
        panic!("NR2 100% failed");
    };
    assert!(!gpu.has_cpu_denoised());
    let new_tag = gpu.gpu().unwrap().denoised_tag().unwrap();
    assert!(!Arc::ptr_eq(&old_tag, &new_tag));
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_nr2, &cpu_nr2, "NR slider change");
    drop(old_tag);
    drop(new_tag);

    // 2b. Switching to another photo while BOTH decodes are alive replaces `gpu.denoised`
    //     immediately via `release_replaced`.
    let photo_live = make_photo(9);
    let tag_before_switch = gpu.gpu().unwrap().denoised_tag().unwrap();
    let cpu_live = cpu.render(&photo_live, &recipe, 120, None, Cancel::NEVER)?;
    let Output::Frame(f_live) = gpu.render_to(
        &photo_live,
        &recipe,
        120,
        None,
        Cancel::NEVER,
        Some(&display),
    )?
    else {
        panic!("Live photo switch Fit failed");
    };
    let tag_after_switch = gpu.gpu().unwrap().denoised_tag().unwrap();
    assert!(!Arc::ptr_eq(&tag_before_switch, &tag_after_switch));
    assert!(!gpu.has_cpu_denoised());
    assert_frame_matches_cpu(gpu.gpu().unwrap(), &f_live, &cpu_live, "Live photo switch");
    drop(tag_before_switch);
    drop(tag_after_switch);
    drop(photo_live);

    // Restore `photo` as active before testing drop + forget_gone.
    let Output::Frame(_) =
        gpu.render_to(&photo, &recipe, 120, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("Restore photo failed");
    };

    // 3. Dropping `photo` releases `recovered` immediately, and the next render clears
    //    `gpu.denoised` via `forget_gone`.
    drop(photo);
    assert_eq!(
        recovered_weak.strong_count(),
        0,
        "GPU-only caches must not keep a dropped photo's recovered image alive"
    );
    let photo_b = make_photo(2);
    let mut no_nr = base_recipe();
    no_nr.noise_chroma = 0.0;
    no_nr.noise_luma = 0.0;
    let _ = gpu.render(&photo_b, &no_nr, 120, None, Cancel::NEVER)?;
    assert!(
        gpu.gpu().unwrap().denoised.is_none(),
        "forget_gone must release GPU denoised buffer once its source photo is gone"
    );
    drop(gpu);

    // 4. Lazy CPU materialization on every required CPU trigger, starting from a warm
    //    GPU-only denoised Fit + 100% state.
    let photo = make_photo(3);
    let mut triggers: Vec<(&str, Recipe, bool)> = Vec::new();
    {
        let mut r = base_recipe();
        r.effects.texture = 0.4;
        triggers.push(("Texture at 100%", r, true));
    }
    {
        let mut r = base_recipe();
        r.retouch.push(RetouchOp {
            mode: RetouchMode::Heal,
            shape: RetouchShape::Spot {
                center: [0.3, 0.3],
                radius: 0.05,
            },
            feather: 0.5,
            opacity: 1.0,
            offset: [0.1, 0.05],
            patch: None,
        });
        triggers.push(("Retouch spot", r, true));
    }
    {
        let mut r = base_recipe();
        r.masks.push(MaskGroup {
            name: "AutoMask".into(),
            components: vec![MaskComponent::new(MaskShape::Brush {
                strokes: vec![BrushStroke {
                    points: Arc::from([[0.25, 0.25], [0.4, 0.35]]),
                    radius: 0.08,
                    feather: 0.4,
                    flow: 1.0,
                    density: 1.0,
                    erase: false,
                    auto_mask: true,
                }],
            })],
            adjust: LocalAdjust {
                exposure: 0.5,
                ..Default::default()
            },
            ..Default::default()
        });
        triggers.push(("Auto Mask brush", r, true));
    }
    {
        let mut r = base_recipe();
        r.masks.push(MaskGroup {
            name: "LumaRange".into(),
            components: vec![MaskComponent::new(MaskShape::LuminanceRange {
                low: 0.2,
                high: 0.7,
                falloff: [0.1, 0.1],
            })],
            adjust: LocalAdjust {
                exposure: 0.4,
                ..Default::default()
            },
            ..Default::default()
        });
        triggers.push(("Luminance range mask", r, true));
    }
    {
        let mut r = base_recipe();
        r.masks.push(MaskGroup {
            name: "MaskClarity".into(),
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.2, 0.2],
                to: [0.8, 0.8],
            })],
            adjust: LocalAdjust {
                clarity: 0.4,
                ..Default::default()
            },
            ..Default::default()
        });
        triggers.push(("Mask clarity", r, true));
    }
    {
        let r = base_recipe();
        triggers.push(("Headless 100% (display: None)", r, false));
    }

    for (label, trigger_recipe, with_display) in triggers {
        let mut r_gpu = new_renderer();
        let warm = base_recipe();
        let Output::Frame(_) =
            r_gpu.render_to(&photo, &warm, 120, None, Cancel::NEVER, Some(&display))?
        else {
            panic!("{label}: warm Fit failed");
        };
        let Output::Frame(_) = r_gpu.render_to(
            &photo,
            &warm,
            0,
            Some(region_100),
            Cancel::NEVER,
            Some(&display),
        )?
        else {
            panic!("{label}: warm 100% failed");
        };
        assert!(
            !r_gpu.has_cpu_denoised(),
            "{label}: warm state should be GPU-only"
        );
        let warm_buf = r_gpu
            .gpu()
            .unwrap()
            .denoised
            .as_ref()
            .unwrap()
            .buffer
            .clone();

        let cpu_ref = cpu.render(&photo, &trigger_recipe, 0, Some(region_100), Cancel::NEVER)?;
        if with_display {
            match r_gpu.render_to(
                &photo,
                &trigger_recipe,
                0,
                Some(region_100),
                Cancel::NEVER,
                Some(&display),
            )? {
                Output::Frame(frame) => {
                    assert_frame_matches_cpu(r_gpu.gpu().unwrap(), &frame, &cpu_ref, label);
                }
                Output::Pixels(px, _) => {
                    assert_pixels_match_cpu(&px, &cpu_ref, label);
                }
            }
        } else {
            let px = r_gpu.render(&photo, &trigger_recipe, 0, Some(region_100), Cancel::NEVER)?;
            assert_pixels_match_cpu(&px, &cpu_ref, label);
        }
        assert!(
            r_gpu.has_cpu_denoised(),
            "{label}: must materialize CPU denoised copy on demand"
        );
        assert!(
            r_gpu.gpu().unwrap().denoised.is_none(),
            "{label}: must release GPU-only denoised slot once materialized"
        );
        let resident = r_gpu.gpu().unwrap().resident.as_ref().unwrap();
        let holds_warm_buf = resident.has_photo_buffer(&warm_buf);
        if label == "Auto Mask brush" {
            assert!(
                holds_warm_buf,
                "{label}: resident path should reuse the existing GPU denoised buffer"
            );
        } else {
            assert!(
                !holds_warm_buf,
                "{label}: must not leave unused full-size denoised GPU buffer pinned in Resident"
            );
        }
    }

    // 5. Simulated transient OOM (cleared `gpu.denoised` with an active tag in flight)
    //    declines cleanly without tripping session-wide `pyramid_fallback`.
    {
        let mut r_oom = new_renderer();
        let warm = base_recipe();
        let recovered = crate::develop::quality::recovered(&photo, Cancel::NEVER)?;
        let denoise = crate::develop::recipe::RenderedRecipe::denoise_with(&warm, None).unwrap();
        let tag = r_oom
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .ensure_denoised_resident(&recovered, &denoise, Cancel::NEVER)?;
        // Simulate `clear_device_caches()` after a transient OOM mid-render.
        r_oom.backend().gpu.as_mut().unwrap().clear_device_caches();
        assert!(r_oom.gpu().unwrap().denoised.is_none());
        let lvl = r_oom
            .backend()
            .run_pyramid(Cancel::NEVER, |g| {
                g.denoised_level(&recovered, &tag, 1, false, Cancel::NEVER)
            })
            .flatten();
        assert!(lvl.is_none());
        assert!(
            r_oom.backend().pyramid_fallback.is_none(),
            "missing denoised tag in denoised_level must not set pyramid_fallback"
        );
        let meas = r_oom
            .backend()
            .run_pyramid(Cancel::NEVER, |g| {
                g.denoised_measurement(&recovered, &tag, true, Cancel::NEVER)
            })
            .flatten();
        assert!(meas.is_none());
        assert!(
            r_oom.backend().pyramid_fallback.is_none(),
            "missing denoised tag in denoised_measurement must not set pyramid_fallback"
        );
        // Subsequent render still uses GPU pyramids cleanly.
        let Output::Frame(_) =
            r_oom.render_to(&photo, &warm, 120, None, Cancel::NEVER, Some(&display))?
        else {
            panic!("Post-OOM Fit failed");
        };
        assert!(r_oom.backend().pyramid_fallback.is_none());
        assert!(r_oom.gpu().unwrap().denoised.is_some());
    }

    // 6. Cancellation in all four new GPU-only entry points returns `Cancelled` without
    //    setting `pyramid_fallback`, and cancelling `readback_denoised` preserves `denoised`.
    {
        let cancelled = std::sync::atomic::AtomicBool::new(true);
        let mut r_can = new_renderer();
        let warm = base_recipe();
        let recovered = crate::develop::quality::recovered(&photo, Cancel::NEVER)?;
        let denoise = crate::develop::recipe::RenderedRecipe::denoise_with(&warm, None).unwrap();
        let err = r_can
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .ensure_denoised_resident(&recovered, &denoise, Cancel::new(&cancelled))
            .err()
            .expect("cancelled ensure_denoised_resident must fail");
        assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
        assert!(r_can.gpu().unwrap().denoised.is_none());

        let tag = r_can
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .ensure_denoised_resident(&recovered, &denoise, Cancel::NEVER)?;
        let err = r_can
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .denoised_level(&recovered, &tag, 1, false, Cancel::new(&cancelled))
            .err()
            .expect("cancelled denoised_level must fail");
        assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
        let err = r_can
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .denoised_measurement(&recovered, &tag, true, Cancel::new(&cancelled))
            .err()
            .expect("cancelled denoised_measurement must fail");
        assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
        let err = r_can
            .backend()
            .gpu
            .as_mut()
            .unwrap()
            .readback_denoised(&recovered, &denoise, false, false, Cancel::new(&cancelled))
            .err()
            .expect("cancelled readback_denoised must fail");
        assert!(err.downcast_ref::<rawmakase_cancel::Cancelled>().is_some());
        assert!(
            r_can.gpu().unwrap().denoised.is_some(),
            "cancelled readback_denoised must keep gpu.denoised for the superseding job"
        );
        assert!(r_can.backend().pyramid_fallback.is_none());
    }

    // 7. AI Denoise combined with manual Color/Luma NR stays GPU-only and matches CPU.
    {
        let ai_photo = make_photo(11);
        let ai_src = crate::develop::AiSource::recover(ai_photo, Cancel::NEVER)?;
        let mut ai_recipe = base_recipe();
        ai_recipe.ai_denoise.enabled = true;
        ai_recipe.ai_denoise.amount = 0.6;
        let mut r_ai_cpu = PreviewRenderer::default();
        r_ai_cpu.set_ai(Some(ai_src.clone()));
        let mut r_ai_gpu = new_renderer();
        r_ai_gpu.set_ai(Some(ai_src));
        let cpu_ai_fit = r_ai_cpu.render(&photo, &ai_recipe, 120, None, Cancel::NEVER)?;
        let Output::Frame(f_ai_fit) =
            r_ai_gpu.render_to(&photo, &ai_recipe, 120, None, Cancel::NEVER, Some(&display))?
        else {
            panic!("AI+NR Fit failed");
        };
        assert!(!r_ai_gpu.has_cpu_denoised());
        assert!(r_ai_gpu.gpu().unwrap().denoised.is_some());
        assert_frame_matches_cpu(r_ai_gpu.gpu().unwrap(), &f_ai_fit, &cpu_ai_fit, "AI+NR Fit");
        let cpu_ai_100 = r_ai_cpu.render(&photo, &ai_recipe, 0, Some(region_100), Cancel::NEVER)?;
        let Output::Frame(f_ai_100) = r_ai_gpu.render_to(
            &photo,
            &ai_recipe,
            0,
            Some(region_100),
            Cancel::NEVER,
            Some(&display),
        )?
        else {
            panic!("AI+NR 100% failed");
        };
        assert!(!r_ai_gpu.has_cpu_denoised());
        assert_frame_matches_cpu(
            r_ai_gpu.gpu().unwrap(),
            &f_ai_100,
            &cpu_ai_100,
            "AI+NR 100%",
        );
    }

    // 8. HDR preview (`render_hdr_to` and `render_hdr_region_preview_to`) stays GPU-only
    //    and matches CPU HDR master.
    {
        let mut hdr_recipe = base_recipe();
        hdr_recipe.shadows = 0.0;
        hdr_recipe.highlights = 0.0;
        hdr_recipe.hdr.enabled = true;
        hdr_recipe.hdr.limit = 4.0;
        let headroom = 4.0f32;
        let valid = hdr_recipe.checked()?;
        let expected_100 = crate::develop::quality::render_hdr_region(
            &photo,
            &valid,
            None,
            region_100,
            Cancel::NEVER,
        )?;
        let mut r_hdr = new_renderer();
        let hdr_fit = r_hdr
            .render_hdr_to(
                &photo,
                &hdr_recipe,
                120,
                None,
                headroom,
                Cancel::NEVER,
                &display,
            )?
            .expect("HDR Fit must render on GPU");
        assert!(!r_hdr.has_cpu_denoised(), "HDR Fit must stay GPU-only");
        assert_eq!(hdr_fit.texture.size(), [120, 90]);
        let hdr_100 = r_hdr
            .render_hdr_to(
                &photo,
                &hdr_recipe,
                0,
                Some(region_100),
                headroom,
                Cancel::NEVER,
                &display,
            )?
            .expect("HDR 100% must render on GPU");
        assert!(!r_hdr.has_cpu_denoised(), "HDR 100% must stay GPU-only");
        let actual = read_hdr_texture(r_hdr.gpu().unwrap(), hdr_100.texture.texture())?;
        let wanted: Vec<[f32; 3]> = expected_100
            .pixels
            .iter()
            .map(|p| crate::color::hdr_output::extended_srgb(*p, headroom))
            .collect();
        let max_hdr_diff = actual
            .iter()
            .flatten()
            .zip(wanted.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            max_hdr_diff < 0.03,
            "HDR 100% GPU-only diverged from CPU HDR master by {max_hdr_diff}"
        );
        let hdr_drag = r_hdr
            .render_hdr_region_preview_to(
                &photo,
                &hdr_recipe,
                region_100,
                headroom,
                Cancel::NEVER,
                &display,
            )?
            .expect("HDR drag preview must render on GPU");
        assert!(
            !r_hdr.has_cpu_denoised(),
            "HDR drag preview must stay GPU-only"
        );
        assert!(hdr_drag.texture.size()[0] > 0 && hdr_drag.texture.size()[1] > 0);
    }

    // 9. GPU measurement copy with `lens_file_correction = false`, cropped `default_crop`,
    //    and negative film `set_measure_crop` matches CPU reference.
    {
        use crate::model::negative::{FilmType, NegativeConversion};
        let mut cropped_photo = make_photo(13);
        cropped_photo.metadata.crop_left = 16;
        cropped_photo.metadata.crop_top = 12;
        cropped_photo.metadata.crop_width = w - 32;
        cropped_photo.metadata.crop_height = h - 24;
        let mut neg_recipe = base_recipe();
        neg_recipe.lens_file_correction = false;
        neg_recipe.crop = [0.05, 0.05, 0.95, 0.95];
        neg_recipe.negative = Some(NegativeConversion {
            base: [1.4, 0.9, 1.2],
            dmin: [0.1, 0.15, 0.2],
            dmax: [1.6, 1.3, 1.5],
            ..NegativeConversion::new(FilmType::Colour)
        });
        let mcrop = Some(crate::develop::MeasureCrop {
            crop: [0.1, 0.1, 0.9, 0.9],
            constrain_crop: false,
        });
        let mut r_neg_cpu = PreviewRenderer::default();
        r_neg_cpu.set_measure_crop(mcrop);
        let mut r_neg_gpu = new_renderer();
        r_neg_gpu.set_measure_crop(mcrop);
        let cpu_neg = r_neg_cpu.render(&cropped_photo, &neg_recipe, 120, None, Cancel::NEVER)?;
        let Output::Frame(f_neg) = r_neg_gpu.render_to(
            &cropped_photo,
            &neg_recipe,
            120,
            None,
            Cancel::NEVER,
            Some(&display),
        )?
        else {
            panic!("Negative cropped Fit failed");
        };
        assert!(!r_neg_gpu.has_cpu_denoised());
        assert_frame_matches_cpu(
            r_neg_gpu.gpu().unwrap(),
            &f_neg,
            &cpu_neg,
            "Negative + crop + lens_file_correction=false",
        );
    }

    // 10. Simulated pyramid_fallback and resident_fallback still render cleanly from
    //     `recovered` with CPU parity and release unused GPU denoised memory.
    let mut r_fb = new_renderer();
    let warm = base_recipe();
    let Output::Frame(_) =
        r_fb.render_to(&photo, &warm, 120, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("fallback warm Fit failed");
    };
    assert!(r_fb.gpu().unwrap().denoised.is_some());
    r_fb.backend().resident_fallback = Some("simulated resident fallback".into());
    let cpu_100 = cpu.render(&photo, &warm, 0, Some(region_100), Cancel::NEVER)?;
    let out_fb = r_fb.render_to(
        &photo,
        &warm,
        0,
        Some(region_100),
        Cancel::NEVER,
        Some(&display),
    )?;
    match out_fb {
        Output::Frame(f) => {
            assert_frame_matches_cpu(r_fb.gpu().unwrap(), &f, &cpu_100, "resident_fallback")
        }
        Output::Pixels(px, _) => assert_pixels_match_cpu(&px, &cpu_100, "resident_fallback"),
    }
    assert!(r_fb.has_cpu_denoised());
    assert!(r_fb.gpu().unwrap().denoised.is_none());

    let mut r_pfb = new_renderer();
    let Output::Frame(_) =
        r_pfb.render_to(&photo, &warm, 120, None, Cancel::NEVER, Some(&display))?
    else {
        panic!("pyramid_fallback warm Fit failed");
    };
    assert!(r_pfb.gpu().unwrap().denoised.is_some());
    r_pfb.backend().pyramid_fallback = Some("simulated pyramid fallback".into());
    let cpu_fit = cpu.render(&photo, &warm, 120, None, Cancel::NEVER)?;
    let out_pfb = r_pfb.render_to(&photo, &warm, 120, None, Cancel::NEVER, Some(&display))?;
    match out_pfb {
        Output::Frame(f) => {
            assert_frame_matches_cpu(r_pfb.gpu().unwrap(), &f, &cpu_fit, "pyramid_fallback")
        }
        Output::Pixels(px, _) => assert_pixels_match_cpu(&px, &cpu_fit, "pyramid_fallback"),
    }
    assert!(r_pfb.has_cpu_denoised());
    assert!(
        r_pfb.gpu().unwrap().denoised.is_none(),
        "pyramid_fallback must drop any previous GPU-only denoised buffer"
    );
    Ok(())
}

/// The photo the threshold views below judge: a green band beyond sRGB on the left,
/// rows from dark to bright on the right, and its camera matrix profile.
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn threshold_photo() -> (
    crate::camera_data::CameraImage,
    std::sync::Arc<crate::camera_profiles::CameraProfile>,
) {
    use crate::camera_data::{CameraImage, Metadata};
    let (w, h) = (96, 64);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1., 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.5235],
        ],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let (x, y) = (i % w, i / w);
                if x < 24 {
                    return [0.03, 0.3, 0.05];
                }
                let v = 0.02 + 0.9 * y as f32 / h as f32 + 0.02 * (x as f32 * 0.7).sin();
                [v * 1.2, v, v * 0.9]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = crate::camera_profiles::CameraProfile::camera_matrix_default(&metadata)
        .unwrap()
        .with_test_tables();
    (image, std::sync::Arc::new(profile))
}
/// An edit of [`threshold_photo`] whose `side` clips: Exposure clips the bright rows'
/// highlights, or darkened, the dark rows crush; Saturation pushes the green band
/// beyond sRGB. `turned` by the Transform panel, it leaves corners without photo.
/// Also the view's color where nothing clips.
fn threshold_edit(
    profile: &std::sync::Arc<crate::camera_profiles::CameraProfile>,
    side: crate::rendered::ClipSide,
    turned: bool,
) -> (Recipe, [f32; 3]) {
    let (exposure, blacks, unclipped) = match side {
        crate::rendered::ClipSide::Highlights => (1.5, 0., [0.; 3]),
        crate::rendered::ClipSide::Shadows => (-2., -1., [1.; 3]),
    };
    let mut recipe = Recipe {
        profile: Some(profile.clone()),
        exposure,
        blacks,
        saturation: 1.,
        ..Default::default()
    };
    if turned {
        recipe.transform.rotate = 10.;
        recipe.transform.scale = 0.8;
    }
    (recipe, unclipped)
}

/// How near a channel's ROMM value must lie to a clipping cutoff for another GPU's
/// float rounding to put it on the other side: a pow an ulp off on NVIDIA's Vulkan
/// did, at one pixel of [`threshold_photo`]. Far below the 1/255 a value moves per
/// level, so a real difference still fails.
const AT_THE_CUTOFF: f32 = 1e-5;

/// Whether a channel's ROMM value lies at `side`'s cutoff, within [`AT_THE_CUTOFF`].
fn at_the_cutoff(romm: f32, side: crate::rendered::ClipSide) -> bool {
    (romm - side.romm_cutoff()).abs() <= AT_THE_CUTOFF
}

/// Asserts the GPU's threshold view of `side` is the CPU's, `expected`, channel for
/// channel, but where `romm`, the CPU's ProPhoto render the view judged, lies at the
/// cutoff: such a channel may land on either side, and only a few may.
fn assert_view_is_the_cpus(
    actual: &[[f32; 3]],
    expected: &[[f32; 3]],
    romm: &[[f32; 3]],
    side: crate::rendered::ClipSide,
    case: &str,
) {
    assert_eq!(actual.len(), expected.len(), "{case}");
    assert_eq!(romm.len(), expected.len(), "{case}");
    let mut flipped = 0;
    for (i, ((a, e), r)) in actual.iter().zip(expected).zip(romm).enumerate() {
        for c in 0..3 {
            if a[c] != e[c] {
                // Only clipped or not, the other way: a view's channel is 0 or 1.
                let flip = (e[c] == 0. || e[c] == 1.) && a[c] == 1. - e[c];
                assert!(
                    flip && at_the_cutoff(r[c], side),
                    "{case}: pixel {i} channel {c}: GPU {a:?} vs CPU {e:?}, ROMM {r:?}"
                );
                flipped += 1;
            }
        }
    }
    assert!(
        flipped <= 4,
        "{case}: {flipped} channels at the cutoff differ"
    );
}

/// A channel an ulp from the cutoff counts as at it, one a level away doesn't, and
/// the view's assertion takes the first and fails on the second.
#[test]
fn a_channel_an_ulp_from_the_cutoff_is_at_it() {
    use crate::rendered::ClipSide;
    for side in ClipSide::BOTH {
        let cutoff = side.romm_cutoff();
        let ulp = |up: bool| {
            f32::from_bits(if up {
                cutoff.to_bits() + 1
            } else {
                cutoff.to_bits() - 1
            })
        };
        assert!(at_the_cutoff(cutoff, side));
        assert!(at_the_cutoff(ulp(true), side) && at_the_cutoff(ulp(false), side));
        assert!(!at_the_cutoff(cutoff - 1. / 255., side) && !at_the_cutoff(f32::NAN, side));
        let (lit, dark) = ([1., 0., 0.], [0., 0., 0.]);
        assert_view_is_the_cpus(
            &[lit],
            &[dark],
            &[[ulp(false), 0.5, 0.5]],
            side,
            "an ulp off",
        );
        let far = std::panic::catch_unwind(|| {
            assert_view_is_the_cpus(&[lit], &[dark], &[[0.5; 3]], side, "far")
        });
        assert!(
            far.is_err(),
            "{side:?}: a channel far from the cutoff must match"
        );
        // At the cutoff, only clipped or not may differ: nothing in between, nor NaN.
        for wrong in [0.5, 128. / 255., f32::NAN] {
            let at = [[ulp(false), 0.5, 0.5]];
            let off = std::panic::catch_unwind(|| {
                assert_view_is_the_cpus(&[[wrong, 0., 0.]], &[dark], &at, side, "not a flip")
            });
            assert!(off.is_err(), "{side:?}: {wrong} is no view's value");
        }
    }
}

/// A threshold view develops in ProPhoto on the GPU and judges what the CPU's view
/// judges: the whole photo, its Fit, a 100% region and that region's reduced drag
/// preview. Turned by the Transform panel, the corners outside the photo show
/// unclipped on both.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn a_threshold_view_on_the_gpu_matches_the_cpus() -> Result<()> {
    use crate::{develop::PreviewRenderer, rendered::ClipSide};
    let (image, profile) = threshold_photo();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let mut cpu = PreviewRenderer::default();
    let cancel = AtomicBool::new(false);
    let region = [10, 8, 60, 40];
    for side in ClipSide::BOTH {
        for turned in [false, true] {
            let (recipe, unclipped) = threshold_edit(&profile, side, turned);
            for p in [&mut gpu, &mut cpu] {
                p.set_threshold(Some(side));
            }
            for (what, max_edge, region) in [
                ("whole", 0, None),
                ("fit", 48, None),
                ("region", 0, Some(region)),
            ] {
                let on_gpu = gpu.render(&image, &recipe, max_edge, region, Cancel::new(&cancel))?;
                assert!(gpu.used_gpu(), "{side:?} {what}: developed on the GPU");
                let on_cpu = cpu.render(&image, &recipe, max_edge, region, Cancel::new(&cancel))?;
                let romm = cpu.threshold_render(
                    &image,
                    &recipe,
                    max_edge,
                    region,
                    false,
                    Cancel::new(&cancel),
                )?;
                assert_view_is_the_cpus(
                    &on_gpu.pixels,
                    &on_cpu.pixels,
                    &romm.pixels,
                    side,
                    &format!("{side:?} {what} {turned}"),
                );
                assert!(
                    on_gpu.pixels.iter().any(|p| *p != unclipped),
                    "{side:?} {what}: something clips"
                );
                assert!(
                    on_gpu.pixels.contains(&unclipped),
                    "{side:?} {what}: not everything"
                );
                if turned && region.is_none() {
                    assert_eq!(on_gpu.pixels[0], unclipped, "{side:?} {what}: the corner");
                }
            }
            let draft = |p: &mut PreviewRenderer| {
                p.render_region_preview(&image, &recipe, region, Cancel::new(&cancel))
            };
            let romm =
                cpu.threshold_render(&image, &recipe, 0, Some(region), true, Cancel::new(&cancel))?;
            assert_view_is_the_cpus(
                &draft(&mut gpu)?.pixels,
                &draft(&mut cpu)?.pixels,
                &romm.pixels,
                side,
                &format!("{side:?} draft {turned}"),
            );
        }
    }
    Ok(())
}

/// Whether a render used the GPU is the photo's render's: judging the photo once more
/// in ProPhoto, which may finish on the CPU, doesn't take it away.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn judging_keeps_the_photos_gpu_use() -> Result<()> {
    use crate::develop::{PreviewRenderer, quality::Output};
    let (w, h) = (48, 32);
    let image = crate::camera_data::CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let v = 0.05 + 0.9 * (i % w) as f32 / w as f32;
                [v * 1.1, v, v * 0.8]
            })
            .collect(),
        metadata: crate::camera_data::Metadata {
            width: w,
            height: h,
            wb: [1.; 3],
            daylight_wb: [1.; 3],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let recipe = Recipe::default();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let mut used = |judged: bool| {
        gpu.set_judged(judged);
        let Ok(Output::Pixels(..)) = gpu.render_to(&image, &recipe, 0, None, Cancel::NEVER, None)
        else {
            panic!("pixels");
        };
        gpu.used_gpu()
    };
    let photo = used(false);
    assert!(photo, "the photo's render used the GPU");
    assert_eq!(used(true), photo);
    Ok(())
}

/// A caller with no histogram to show ([`PreviewRenderer::set_judged`], as
/// rawmakase-core) gets frames with none counted, and so no second render for it;
/// clipping warnings it asks for are still judged.
///
/// [`PreviewRenderer::set_judged`]: crate::develop::PreviewRenderer::set_judged
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_unjudged_renderer_counts_no_histogram_but_keeps_its_warnings() -> Result<()> {
    use crate::{
        develop::{PreviewRenderer, quality::Output},
        rendered::{ClipOverlay, ClipSide, Histogram},
    };
    let (image, profile) = threshold_photo();
    let (recipe, _) = threshold_edit(&profile, ClipSide::Highlights, false);
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    gpu.set_judged(false);
    let cancel = AtomicBool::new(false);
    let frame = |gpu: &mut PreviewRenderer, clipping: ClipOverlay| {
        let display = super::Display {
            slot: super::Slot::Whole,
            clipping,
            monitor: None,
            navigator: None,
            thumbnail: None,
            scope: None,
            samples: false,
            pixels: true,
        };
        match gpu.render_to(
            &image,
            &recipe,
            0,
            None,
            Cancel::new(&cancel),
            Some(&display),
        ) {
            Ok(Output::Frame(frame)) => frame,
            _ => panic!("not presented"),
        }
    };
    let plain = frame(&mut gpu, ClipOverlay::NONE);
    assert_eq!(*plain.histogram, Histogram::EMPTY);
    let warned = frame(
        &mut gpu,
        ClipOverlay {
            highlights: true,
            ..ClipOverlay::NONE
        },
    );
    assert_eq!(*warned.histogram, Histogram::EMPTY);
    let (_, _, rgba) = warned.pixels.as_ref().expect("the frame's pixels");
    assert!(
        rgba.as_chunks::<4>()
            .0
            .iter()
            .any(|p| [p[0], p[1], p[2]] == ClipOverlay::HIGHLIGHT_COLOR),
        "the warnings show"
    );
    let kept_judged = gpu
        .gpu()
        .unwrap()
        .judged_buffer()
        .expect("judged buffer allocated")
        .clone();
    let _ = frame(&mut gpu, ClipOverlay::NONE);
    assert_eq!(
        gpu.gpu().unwrap().judged_buffer(),
        Some(&kept_judged),
        "an unjudged frame keeps the judged buffer"
    );
    let _ = frame(
        &mut gpu,
        ClipOverlay {
            highlights: true,
            ..ClipOverlay::NONE
        },
    );
    assert_eq!(
        gpu.gpu().unwrap().judged_buffer(),
        Some(&kept_judged),
        "the next judged frame reuses the kept buffer"
    );
    Ok(())
}

/// Point Color's Visualize Range grays the photo shown, but the histogram and the
/// clipping warnings judge the photo as its swatches adjust it, as an export and the
/// threshold view do: a frame with the range shown counts and warns as one without.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn visualize_range_leaves_a_frames_histogram_and_warnings_alone() -> Result<()> {
    use crate::{
        develop::{PreviewRenderer, quality::Output},
        model::point_color::{PointColor, visualize_range},
        rendered::{ClipOverlay, ClipSide},
    };
    let (image, profile) = threshold_photo();
    let (mut recipe, _) = threshold_edit(&profile, ClipSide::Highlights, false);
    recipe.point_colors = vec![PointColor::sampled([0.3, 0.5, 0.4])];
    let mut shown = recipe.clone();
    shown.point_colors = visualize_range(&recipe.point_colors, 0).unwrap();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: ClipOverlay {
            shadows: true,
            highlights: true,
        },
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    let cancel = AtomicBool::new(false);
    let mut frame = |r: &Recipe| match gpu.render_to(
        &image,
        r,
        0,
        None,
        Cancel::new(&cancel),
        Some(&display),
    ) {
        Ok(Output::Frame(frame)) => frame,
        _ => panic!("not presented"),
    };
    let (plain, visualized) = (frame(&recipe), frame(&shown));
    let warnings = |f: &super::Frame| -> Vec<bool> {
        let (_, _, rgba) = f.pixels.as_ref().expect("the frame's pixels");
        rgba.as_chunks::<4>()
            .0
            .iter()
            .map(|p| [p[0], p[1], p[2]] == ClipOverlay::HIGHLIGHT_COLOR)
            .collect()
    };
    assert_ne!(plain.pixels, visualized.pixels, "the range shows");
    assert!(warnings(&plain).contains(&true), "something clips");
    assert_eq!(warnings(&visualized), warnings(&plain));
    assert_eq!(visualized.histogram.clipped, plain.histogram.clipped);
    // The range's shader variant rounds a little differently: a value on a bin's
    // edge may land in the bin beside it.
    for (a, b) in visualized.histogram.bins.iter().zip(&plain.histogram.bins) {
        let moved: u32 = a.iter().zip(b).map(|(a, b)| a.abs_diff(*b)).sum();
        assert!(moved <= 4, "{moved} counts in another bin");
    }
    Ok(())
}

/// Presented on the GPU as the photo is, into the texture the viewport draws, a
/// threshold view shows what the CPU's view of the same edit shows, on every preview
/// path: the whole photo, its Fit, a 100% region and that region's drag preview, with
/// sharpening, a vignette and grain finished in ProPhoto, and the corners of a photo
/// turned by the Transform panel unclipped. Its histogram is the photo's, counted
/// in Melissa RGB from the view's own ProPhoto pixels as the CPU counts them, so it
/// stays live while the view shows; a region's, as ever, is never counted.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn a_threshold_view_presented_on_the_gpu_matches_the_cpus() -> Result<()> {
    use crate::{
        develop::{PreviewRenderer, quality::Output},
        rendered::{ClipSide, Histogram},
    };
    let (image, profile) = threshold_photo();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let mut cpu = PreviewRenderer::default();
    let cancel = AtomicBool::new(false);
    let region = [10, 8, 60, 40];
    let display = |slot| super::Display {
        slot,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    for side in ClipSide::BOTH {
        for (turned, finished) in [(false, false), (true, false), (false, true), (true, true)] {
            let (mut recipe, unclipped) = threshold_edit(&profile, side, turned);
            if finished {
                recipe.sharpening = 0.6;
                recipe.effects.vignette = -0.4;
                recipe.effects.grain = 0.3;
            }
            for p in [&mut gpu, &mut cpu] {
                p.set_threshold(Some(side));
            }
            for (what, max_edge, at, preview) in [
                ("whole", 0, None, false),
                ("fit", 48, None, false),
                ("region", 0, Some(region), false),
                ("draft", 0, Some(region), true),
            ] {
                let slot = match at {
                    Some(_) => super::Slot::Region,
                    None => super::Slot::Whole,
                };
                let shown = Some(display(slot));
                let (on_gpu, on_cpu) = match (preview, at) {
                    (true, Some(at)) => (
                        gpu.render_region_preview_to(
                            &image,
                            &recipe,
                            at,
                            Cancel::new(&cancel),
                            shown.as_ref(),
                        )?,
                        cpu.render_region_preview_to(
                            &image,
                            &recipe,
                            at,
                            Cancel::new(&cancel),
                            None,
                        )?,
                    ),
                    _ => (
                        gpu.render_to(
                            &image,
                            &recipe,
                            max_edge,
                            at,
                            Cancel::new(&cancel),
                            shown.as_ref(),
                        )?,
                        cpu.render_to(&image, &recipe, max_edge, at, Cancel::new(&cancel), None)?,
                    ),
                };
                let case = format!("{side:?} {what}, turned {turned}, finished {finished}");
                let Output::Frame(frame) = on_gpu else {
                    panic!("{case}: not presented");
                };
                let Output::Pixels(on_cpu, judged) = on_cpu else {
                    panic!("{case}: pixels");
                };
                if at.is_some() {
                    assert_eq!(*frame.histogram, Histogram::EMPTY, "{case}");
                } else {
                    let (gpu, cpu) = (&frame.histogram, &judged.histogram);
                    assert_eq!(gpu.total(), cpu.total(), "{case}: the photo's pixels");
                    let clipped =
                        |h: &Histogram| [h.clipped.shadows, h.clipped.highlights].concat();
                    for (g, c) in clipped(gpu).into_iter().zip(clipped(cpu)) {
                        assert!(g.abs_diff(c) <= c / 100 + 2, "{case}: clipped {g} vs {c}");
                    }
                }
                let (w, h, rgba) = frame.pixels.expect("the frame's pixels");
                assert_eq!((w, h), (on_cpu.width, on_cpu.height), "{case}");
                assert_eq!(
                    rgba.len(),
                    4 * (w * h) as usize,
                    "{case}: the frame's bytes"
                );
                assert!(
                    rgba.as_chunks::<4>().0.iter().all(|p| p[3] == 255),
                    "{case}"
                );
                let shown: Vec<[f32; 3]> = rgba
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|p| [p[0], p[1], p[2]].map(|v| v as f32 / 255.))
                    .collect();
                let romm = cpu.threshold_render(
                    &image,
                    &recipe,
                    max_edge,
                    at,
                    preview,
                    Cancel::new(&cancel),
                )?;
                assert_view_is_the_cpus(&shown, &on_cpu.pixels, &romm.pixels, side, &case);
                assert!(on_cpu.pixels.contains(&unclipped), "{case}: not everything");
                assert!(
                    on_cpu.pixels.iter().any(|p| *p != unclipped),
                    "{case}: something clips"
                );
            }
        }
    }
    Ok(())
}

/// A threshold view at 100% of a photo whose noise reduction stays on the GPU reads
/// the noise-reduced photo back, as a render with no display does, and leaves it on
/// the GPU; once the view ends, that CPU copy goes, and the photo's 100% region is
/// GPU-only again, without running noise reduction again.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
#[allow(clippy::approx_constant)] // Exact camera matrix coefficients.
fn a_threshold_view_leaves_no_cpu_denoised_copy_behind() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{PreviewRenderer, quality::Output},
        rendered::ClipSide,
    };
    use std::sync::Arc;
    let (w, h) = (320u32, 240u32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [2.02, 1.0, 1.89],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.524],
        ],
        ..Default::default()
    };
    let photo = CameraImage {
        width: w,
        height: h,
        pixels: (0..w * h)
            .map(|i| {
                let noise = ((i.wrapping_mul(2654435761) >> 13) & 0xff) as f32 / 255. - 0.5;
                let v = 0.2 + 0.6 * (i % w) as f32 / w as f32;
                [
                    v * 1.15 + noise * 0.08,
                    v + noise * 0.04,
                    v * 0.85 - noise * 0.09,
                ]
            })
            .collect(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let recipe = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata)
                .unwrap()
                .with_test_tables(),
        )),
        exposure: 1.,
        noise_chroma: 0.35,
        noise_luma: 0.25,
        ..Default::default()
    };
    let display = super::Display {
        slot: super::Slot::Region,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let region = Some([32, 24, 160, 120]);
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let presented = |gpu: &mut PreviewRenderer, recipe: &Recipe| {
        let out = gpu.render_to(&photo, recipe, 0, region, Cancel::NEVER, Some(&display));
        assert!(
            matches!(out, Ok(Output::Frame(_))),
            "{:?}",
            gpu.fallback_reason()
        );
        assert!(!gpu.has_cpu_denoised(), "GPU-only");
    };
    presented(&mut gpu, &recipe);
    let denoised = gpu.gpu_denoised().expect("noise reduced on the GPU");
    gpu.set_threshold(Some(ClipSide::Highlights));
    gpu.render(&photo, &recipe, 0, region, Cancel::NEVER)?;
    assert!(gpu.has_cpu_denoised(), "the view reads the photo back");
    gpu.render(&photo, &recipe, 0, region, Cancel::NEVER)?;
    assert!(gpu.has_cpu_denoised(), "and keeps it while it shows");
    gpu.set_threshold(None);
    assert!(!gpu.has_cpu_denoised(), "the view's copy goes with it");
    presented(&mut gpu, &recipe);
    // The photo's noise reduction stayed on the GPU through the view: the render
    // after it doesn't run it again.
    assert!(
        gpu.gpu_denoised()
            .is_some_and(|kept| std::sync::Arc::ptr_eq(&kept, &denoised)),
        "the GPU's noise-reduced photo outlives the view"
    );
    // A copy made before the view stays; one the view makes in its place, for
    // other noise reduction, goes.
    gpu.render(&photo, &recipe, 0, region, Cancel::NEVER)?;
    assert!(
        gpu.has_cpu_denoised(),
        "a render with no display reads it back"
    );
    gpu.set_threshold(Some(ClipSide::Shadows));
    gpu.render(&photo, &recipe, 0, region, Cancel::NEVER)?;
    gpu.set_threshold(None);
    assert!(
        gpu.has_cpu_denoised(),
        "the copy from before the view stays"
    );
    let more = Recipe {
        noise_luma: 0.5,
        ..recipe.clone()
    };
    gpu.set_threshold(Some(ClipSide::Shadows));
    gpu.render(&photo, &more, 0, region, Cancel::NEVER)?;
    gpu.set_threshold(None);
    assert!(!gpu.has_cpu_denoised(), "the view's replacement goes");
    presented(&mut gpu, &more);
    Ok(())
}

/// The threshold view of an edit with HDR on, judged on its HDR master
/// (`PreviewRenderer::set_threshold_hdr`): where the GPU port can't render it, the
/// CPU's master of the 100% region or of the whole photo within the edge, as
/// `threshold::view_hdr` judges it, light within the headroom and beyond it both
/// marked; the shadows' view too.
#[test]
fn an_hdr_threshold_view_judges_the_cpu_master() -> Result<()> {
    use crate::develop::threshold::view_hdr;
    use crate::develop::{HdrThreshold, PreviewRenderer, render_hdr_preview, render_hdr_region};
    use crate::rendered::{ClipSide, HdrLight};
    let (image, _) = hdr_fixture();
    let recipe = hdr_recipes(&image)[1].clone();
    let valid = recipe.checked()?;
    let judge = HdrThreshold {
        headroom: 2.,
        visualize: false,
    };
    let mut renderer = PreviewRenderer::default();
    renderer.set_threshold_hdr(Some(judge));
    for side in ClipSide::BOTH {
        renderer.set_threshold(Some(side));
        for (edge, region) in [(64, None), (0, Some([37, 3, 150, 9])), (0, None)] {
            let master = match region {
                // The whole photo at full size is the master itself.
                None if edge == 0 => {
                    crate::develop::render_hdr(&image, &valid, None, 0, Cancel::NEVER)?
                }
                None => render_hdr_preview(&image, &valid, None, edge, Cancel::NEVER)?,
                Some(r) => render_hdr_region(&image, &valid, None, r, Cancel::NEVER)?,
            };
            let master = crate::rendered::Rendered {
                width: master.width,
                height: master.height,
                pixels: master.pixels,
            };
            let expected = view_hdr(master, side, judge, recipe.hdr.peak());
            let view = renderer.render(&image, &recipe, edge, region, Cancel::NEVER)?;
            assert_eq!(view.pixels, expected.pixels, "{side:?} {region:?}");
            if side == ClipSide::Highlights {
                let shade = |c: [u8; 3]| c.map(|v| f32::from(v) / 255.);
                for want in [
                    [0.; 3],
                    shade(HdrLight::WITHIN_COLOR),
                    shade(HdrLight::BEYOND_COLOR),
                ] {
                    assert!(view.pixels.contains(&want), "{want:?} in {region:?}");
                }
            }
        }
    }
    Ok(())
}

/// On the GPU, the threshold view of an HDR master rendered without a display reads
/// the master back after sharpening and the limit, and judges it as the CPU's master
/// is judged: at full size, in a 100% region and at Fit, with nothing presented.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_hdr_threshold_view_on_the_gpu_judges_the_cpu_master() -> Result<()> {
    use crate::develop::threshold::view_hdr;
    use crate::develop::{HdrThreshold, PreviewRenderer, render_hdr, render_hdr_region};
    use crate::rendered::ClipSide;
    let (image, _) = hdr_fixture();
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    let mut recipes = hdr_recipes(&image);
    recipes[1].sharpening = 0.6;
    for visualize in [false, true] {
        let judge = HdrThreshold {
            headroom: 2.,
            visualize,
        };
        renderer.set_threshold_hdr(Some(judge));
        for (i, recipe) in recipes.iter().enumerate() {
            let valid = recipe.checked()?;
            for side in ClipSide::BOTH {
                renderer.set_threshold(Some(side));
                for region in [None, Some([37, 3, 150, 9])] {
                    let master = match region {
                        None => render_hdr(&image, &valid, None, 0, Cancel::NEVER)?,
                        Some(r) => render_hdr_region(&image, &valid, None, r, Cancel::NEVER)?,
                    };
                    let master = crate::rendered::Rendered {
                        width: master.width,
                        height: master.height,
                        pixels: master.pixels,
                    };
                    let expected = view_hdr(master, side, judge, recipe.hdr.peak());
                    let view = renderer.render(&image, recipe, 0, region, Cancel::NEVER)?;
                    assert!(
                        renderer.used_gpu(),
                        "recipe {i}: {:?}",
                        renderer.fallback_reason()
                    );
                    assert_eq!((view.width, view.height), (expected.width, expected.height));
                    // Pixels at a threshold may land on either side of it.
                    let differ = (view.pixels.iter().zip(&expected.pixels))
                        .filter(|(a, b)| a != b)
                        .count();
                    eprintln!(
                        "recipe {i}, {side:?}, {region:?}, visualize {visualize}: {differ} differ"
                    );
                    assert!(
                        differ * 200 <= view.pixels.len(),
                        "recipe {i}, {side:?}, {region:?}: {differ} of {} differ",
                        view.pixels.len()
                    );
                }
                // Fit, from the pyramid, on the GPU too.
                let fit = renderer.render(&image, recipe, 64, None, Cancel::NEVER)?;
                assert_eq!((fit.width, fit.height), (64, 4));
                assert!(renderer.used_gpu(), "recipe {i}: Fit");
            }
        }
    }
    Ok(())
}

/// Presented on the GPU into the texture the viewport draws, with nothing read back,
/// the threshold view of an HDR master shows what [`view_hdr`] shows of the same GPU
/// master read back, byte for byte, on every preview path (the whole photo, its Fit,
/// a 100% region and that region's drag preview), at a headroom of 1, of 2 and past
/// the limit, with Visualize HDR off and on, and with the corners of a turned photo
/// unclipped. Its frame counts no histogram: the master's is measured apart.
///
/// [`view_hdr`]: crate::develop::threshold::view_hdr
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_hdr_threshold_view_presented_on_the_gpu_matches_its_master_judged() -> Result<()> {
    use crate::develop::{HdrThreshold, PreviewRenderer, quality::Output};
    use crate::rendered::{ClipSide, HDR_STOP_COLORS, HdrLight, Histogram, unit_to_u8};
    let (image, _) = hdr_fixture();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "{:?}", gpu.fallback_reason());
    let display = |slot| super::Display {
        slot,
        clipping: crate::rendered::ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    let mut recipes = hdr_recipes(&image);
    recipes[1].sharpening = 0.6;
    // Turned and shrunk by the Transform panel: corners outside the photo, which both
    // sides leave unclipped.
    let mut turned = recipes[1].clone();
    turned.transform.rotate = 10.;
    turned.transform.scale = 0.8;
    recipes.push(turned);
    let region = [37, 3, 150, 9];
    let opaque = |c: [u8; 3]| [c[0], c[1], c[2], 255];
    for (i, recipe) in recipes.iter().enumerate() {
        let peak = recipe.hdr.peak();
        for headroom in [1., 2., 2. * peak] {
            for visualize in [false, true] {
                let judge = HdrThreshold {
                    headroom,
                    visualize,
                };
                gpu.set_threshold_hdr(Some(judge));
                for side in ClipSide::BOTH {
                    gpu.set_threshold(Some(side));
                    for (what, max_edge, at, draft) in [
                        ("whole", 0, None, false),
                        ("fit", 64, None, false),
                        ("region", 0, Some(region), false),
                        ("draft", 0, Some(region), true),
                    ] {
                        let case = format!(
                            "recipe {i}, {side:?} {what}, headroom {headroom}, visualize {visualize}"
                        );
                        let slot = match at {
                            Some(_) => super::Slot::Region,
                            None => super::Slot::Whole,
                        };
                        let shown = display(slot);
                        let (presented, read) = match (draft, at) {
                            (true, Some(at)) => (
                                gpu.render_region_preview_to(
                                    &image,
                                    recipe,
                                    at,
                                    Cancel::NEVER,
                                    Some(&shown),
                                )?,
                                gpu.render_region_preview(&image, recipe, at, Cancel::NEVER)?,
                            ),
                            _ => (
                                gpu.render_to(
                                    &image,
                                    recipe,
                                    max_edge,
                                    at,
                                    Cancel::NEVER,
                                    Some(&shown),
                                )?,
                                gpu.render(&image, recipe, max_edge, at, Cancel::NEVER)?,
                            ),
                        };
                        assert!(gpu.used_gpu(), "{case}: {:?}", gpu.fallback_reason());
                        let Output::Frame(frame) = presented else {
                            panic!("{case}: not presented");
                        };
                        assert_eq!(*frame.histogram, Histogram::EMPTY, "{case}");
                        let (w, h, rgba) = frame.pixels.expect("the frame's pixels");
                        assert_eq!((w, h), (read.width, read.height), "{case}");
                        let expected: Vec<u8> = (read.pixels.iter())
                            .flat_map(|p| [p[0], p[1], p[2], 1.].map(unit_to_u8))
                            .collect();
                        assert_eq!(rgba, expected, "{case}");
                        if side == ClipSide::Highlights && i == 1 && what == "whole" {
                            let mut wants = vec![[0, 0, 0, 255]];
                            wants.extend(match (visualize, headroom) {
                                (true, _) => vec![opaque(HDR_STOP_COLORS[0])],
                                (false, 1.) => vec![opaque(HdrLight::BEYOND_COLOR)],
                                (false, _) => vec![
                                    opaque(HdrLight::WITHIN_COLOR),
                                    opaque(HdrLight::BEYOND_COLOR),
                                ],
                            });
                            for want in wants {
                                assert!(
                                    rgba.as_chunks::<4>().0.contains(&want),
                                    "{case}: {want:?}"
                                );
                            }
                        }
                        if side == ClipSide::Shadows && i == 1 && what == "whole" {
                            let pixels = rgba.as_chunks::<4>().0;
                            assert!(pixels.contains(&[255; 4]), "{case}: not everything");
                            assert!(pixels.iter().any(|p| *p != [255; 4]), "{case}: something");
                        }
                    }
                }
            }
        }
    }
    Ok(())
}

#[test]
fn denoised_readback_keeps_the_ai_sources_ca() -> Result<()> {
    use crate::develop::recipe::RenderedRecipe;
    let (plain, mut recipe) = synthetic_hdr_image(8, 8, vec![[0.3; 3]; 64]);
    let ai = crate::develop::AiSource::recover(plain.clone(), Cancel::NEVER)?;
    recipe.switch_ai_denoise(true);
    recipe.noise_chroma = 0.;
    recipe.noise_luma = 0.3;
    let denoise = recipe.denoise_for(&plain, Some(&ai)).unwrap();
    // Turning on CA can reuse the same resident pixels when Color NR is off.
    recipe.lens_ca = true;
    assert_eq!(
        recipe.denoise_for(&plain, Some(&ai)).as_ref(),
        Some(&denoise)
    );
    let out = denoised_readback(&plain, &denoise, 8, 8, vec![[0.3; 3]; 64]);
    assert!(std::sync::Arc::ptr_eq(
        &out.metadata.lateral_ca,
        &ai.image().metadata.lateral_ca,
    ));
    Ok(())
}

/// Synthetic identity-matrix camera image and matching HDR-enabled recipe for GPU
/// HDR threshold corner tests.
fn synthetic_hdr_image(
    w: u32,
    h: u32,
    pixels: Vec<[f32; 3]>,
) -> (crate::camera_data::CameraImage, Recipe) {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::CameraProfile;
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut recipe = Recipe {
        profile: CameraProfile::camera_matrix_default(&image.metadata).map(std::sync::Arc::new),
        ..Default::default()
    };
    recipe.hdr.enabled = true;
    (image, recipe)
}

/// On the GPU too, an HDR master's threshold view leaves the corners a transform
/// leaves outside the photo unclipped, though sharpening takes their white above
/// white along its edge: at Fit, at 100% and in a region's drag preview, which reads
/// the master back on the pyramid level's grid.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_hdr_threshold_view_on_the_gpu_shows_the_corners_unclipped() -> Result<()> {
    use crate::develop::{HdrThreshold, PreviewRenderer};
    use crate::rendered::ClipSide;
    let (w, h) = (320u32, 240u32);
    // A dark photo, which nothing takes above white.
    let (image, mut recipe) = synthetic_hdr_image(w, h, vec![[0.02, 0.02, 0.01]; (w * h) as usize]);
    recipe.sharpening = 1.;
    recipe.transform.rotate = 10.;
    recipe.transform.scale = 0.8;
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    renderer.set_threshold_hdr(Some(HdrThreshold {
        headroom: 2.,
        visualize: false,
    }));
    renderer.set_threshold(Some(ClipSide::Highlights));
    let views = [
        (
            "Fit",
            renderer.render(&image, &recipe, 160, None, Cancel::NEVER)?,
        ),
        (
            "100%",
            renderer.render(&image, &recipe, 0, Some([0, 0, 120, 90]), Cancel::NEVER)?,
        ),
        (
            "drag preview",
            renderer.render_region_preview(&image, &recipe, [0, 0, 120, 90], Cancel::NEVER)?,
        ),
    ];
    assert!(renderer.used_gpu(), "{:?}", renderer.fallback_reason());
    for (what, view) in views {
        let lit = view.pixels.iter().filter(|p| **p != [0.; 3]).count();
        assert_eq!(lit, 0, "{what}: {lit} lit of {}", view.pixels.len());
    }
    Ok(())
}

/// On the GPU, an HDR master's threshold view marks the corners on the grid the
/// render sampled: a Fit from a pyramid level whose layout isn't the full photo's
/// takes no light above white along a transformed edge for a corner. What it lights
/// is what the presented master shows above white (a neutral photo, unsharpened, so
/// the corners' white stays at white and the channels agree in any primaries).
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn an_hdr_threshold_view_on_the_gpu_marks_the_corners_on_its_grid() -> Result<()> {
    use crate::develop::{HdrThreshold, PreviewRenderer};
    use crate::rendered::ClipSide;
    let (w, h) = (128u32, 65u32);
    let pixels = (0..w * h)
        .map(|i| [0.05 + 0.3 * (i % w) as f32 / w as f32; 3])
        .collect();
    let (image, mut recipe) = synthetic_hdr_image(w, h, pixels);
    recipe.sharpening = 0.;
    recipe.exposure = 3.;
    recipe.transform.rotate = 10.;
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    let display = super::Display {
        slot: super::Slot::Whole,
        clipping: Default::default(),
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: false,
    };
    let frame = renderer
        .render_hdr_to(&image, &recipe, 48, None, 40., Cancel::NEVER, &display)?
        .expect("the GPU presents the master");
    let shown = read_hdr_texture(renderer.gpu().unwrap(), frame.texture.texture())?;
    let above: Vec<bool> = shown.iter().map(|p| p.iter().any(|v| *v > 1.)).collect();
    assert!(above.iter().any(|a| *a), "light above white");
    renderer.set_threshold_hdr(Some(HdrThreshold {
        headroom: 2.,
        visualize: false,
    }));
    renderer.set_threshold(Some(ClipSide::Highlights));
    let view = renderer.render(&image, &recipe, 48, None, Cancel::NEVER)?;
    assert!(renderer.used_gpu(), "{:?}", renderer.fallback_reason());
    assert_eq!(view.pixels.len(), above.len());
    let lit: Vec<bool> = view.pixels.iter().map(|p| *p != [0.; 3]).collect();
    let differ: Vec<usize> = (0..lit.len()).filter(|&i| lit[i] != above[i]).collect();
    assert!(
        differ.is_empty(),
        "{} differ, first at {:?}",
        differ.len(),
        differ.first()
    );
    Ok(())
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_matches_cpu_for_open_profile_out_of_gamut_clamp() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::open;
    use crate::develop::PreviewRenderer;
    use std::sync::Arc;
    let metadata = Metadata {
        make: "Canon".into(),
        model: "EOS R50".into(),
        cam_xyz: [
            [0.9269, -0.2012, -0.1107],
            [-0.3990, 1.1762, 0.2527],
            [-0.0569, 0.2093, 0.4913],
        ],
        wb: [1.7265625, 1.0, 1.6953125],
        width: 32,
        height: 32,
        crop_width: 32,
        crop_height: 32,
        ..Metadata::default()
    };
    let pixels: Vec<[f32; 3]> = (0..32 * 32)
        .map(|i| {
            let x = (i % 32) as f32 / 31.;
            let y = (i / 32) as f32 / 31.;
            // Span from narrowband purple/blue LEDs (negative ProPhoto G) to neutral grey.
            [0.03 + 0.2 * x, 0.01 + 0.18 * y, 0.25 + 0.3 * (1. - y)]
        })
        .collect();
    let image = CameraImage {
        width: 32,
        height: 32,
        pixels: pixels.into(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut cpu = PreviewRenderer::default();
    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    for profile in [
        open::standard(&metadata).unwrap(),
        open::color(&metadata).unwrap(),
    ] {
        let recipe = Recipe {
            sharpening: 0.,
            profile: Some(Arc::new(profile)),
            ..Recipe::default()
        };
        let cpu_out = cpu.render(&image, &recipe, 0, None, Cancel::NEVER)?;
        let gpu_out = gpu.render(&image, &recipe, 0, None, Cancel::NEVER)?;
        assert!(gpu.used_gpu(), "{:?}", gpu.fallback_reason());
        let max_diff = cpu_out
            .pixels
            .iter()
            .zip(&gpu_out.pixels)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-3,
            "{}: CPU/GPU max_diff={max_diff}",
            recipe.profile.as_ref().unwrap().name
        );
    }
    Ok(())
}

/// Hardware parity for the 3D `Rgba8Unorm` monitor LUT texture (asymmetric
/// non-linear R/G/B transform verifying axis order and trilinear interpolation)
/// and cached parallel `samples` readback on a frame above the parallel threshold.
#[test]
#[ignore = "requires a real GPU adapter"]
fn monitor_lut_3d_texture_and_parallel_samples_readback_match_cpu() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::develop::{PreviewRenderer, quality::Output};
    use crate::rendered::ClipOverlay;
    use std::sync::Arc;
    let (w, h) = (640u32, 480u32); // 307,200 px >= 256*1024 parallel threshold
    let metadata = Metadata {
        cam_xyz: [
            [0.9269, -0.2012, -0.1107],
            [-0.3990, 1.1762, 0.2527],
            [-0.0569, 0.2093, 0.4913],
        ],
        width: w,
        height: h,
        crop_width: w,
        crop_height: h,
        wb: [1.7, 1., 1.6],
        ..Metadata::default()
    };
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let x = (i % w) as f32 / (w - 1) as f32;
            let y = (i / w) as f32 / (h - 1) as f32;
            [0.02 + 0.9 * x, 0.02 + 0.9 * y, 0.02 + 0.9 * (1. - x) * y]
        })
        .collect();
    let image = Arc::new(CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    });
    let recipe = Recipe {
        sharpening: 0.,
        ..Recipe::default()
    };
    let transform = |rgb: &mut [u8]| {
        for p in rgb.as_chunks_mut::<3>().0 {
            let (r, g, b) = (p[0] as f32 / 255., p[1] as f32 / 255., p[2] as f32 / 255.);
            // Asymmetric non-linear mapping so swapped U/V/W axes fail immediately.
            p[0] = ((0.6 * b + 0.4 * r * r) * 255.).round().clamp(0., 255.) as u8;
            p[1] = ((0.7 * r.powf(1.3) + 0.3 * g) * 255.)
                .round()
                .clamp(0., 255.) as u8;
            p[2] = ((0.5 * g + 0.5 * (1. - b)) * 255.).round().clamp(0., 255.) as u8;
        }
    };
    let lut = Arc::new(MonitorLut::sample(|rgb| {
        transform(rgb);
        Ok(())
    })?);
    let mut cpu = PreviewRenderer::default();
    let cpu_out = cpu.render(&image, &recipe, w, None, Cancel::NEVER)?;
    let cpu_plain = cpu_out.rgb8();
    let mut cpu_mon = cpu_plain.clone();
    transform(&mut cpu_mon);

    let mut gpu = PreviewRenderer::with_gpu(&Default::default());
    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: Some(lut),
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: true,
        pixels: true,
    };
    let Output::Frame(frame) =
        gpu.render_to(&image, &recipe, w, None, Cancel::NEVER, Some(&display))?
    else {
        anyhow::bail!("GPU fell back to CPU: {:?}", gpu.fallback_reason());
    };
    let (sw, sh, samples_rgb) = frame.samples.expect("samples requested");
    assert_eq!((sw, sh), (w, h));
    let max_plain_diff = samples_rgb
        .iter()
        .zip(&cpu_plain)
        .map(|(&a, &b)| a.abs_diff(b))
        .max()
        .unwrap_or(0);
    assert!(
        max_plain_diff <= 1,
        "pre-monitor samples readback drifted from CPU: max_diff={max_plain_diff}"
    );
    let (pw, ph, rgba) = frame.pixels.expect("pixels requested");
    assert_eq!((pw, ph), (w, h));
    let max_mon_diff = rgba
        .as_chunks::<4>()
        .0
        .iter()
        .zip(cpu_mon.as_chunks::<3>().0)
        .flat_map(|(g, c)| (0..3).map(move |ch| g[ch].abs_diff(c[ch])))
        .max()
        .unwrap_or(0);
    assert!(
        max_mon_diff <= 1,
        "3D monitor LUT texture drifted from CPU display_transform: max_diff={max_mon_diff}"
    );
    Ok(())
}

/// Packed GPU mask weights are computed lazily once per `MaskWeights` and shared in O(1)
/// across slider-only `with_deltas` updates when the group count stays unchanged.
#[test]
fn mask_weights_packed_caches_and_shares_across_delta_updates() {
    use crate::develop::masks::MaskWeights;
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use std::sync::Arc;
    let group = |exposure: f32| MaskGroup {
        adjust: LocalAdjust {
            exposure,
            ..Default::default()
        },
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.2, 0.5],
            to: [0.8, 0.5],
        })],
        ..Default::default()
    };
    let deltas = vec![[0f32; crate::develop::masks::local::LEN]; 2];
    let w1 = MaskWeights::new(deltas, Arc::new(vec![64, 192, 128, 0, 255, 32]));
    let p1 = w1.packed();
    let p2 = w1.packed();
    assert!(Arc::ptr_eq(&p1, &p2), "second packed() call reuses Arc");
    let empty = crate::develop::filters::ResolvedFilters::none();
    let updated = [group(1.25), group(-0.5)];
    let w2 = w1.with_deltas(&updated, &empty).unwrap();
    let p3 = w2.packed();
    assert!(
        Arc::ptr_eq(&p1, &p3),
        "slider-only with_deltas preserves cached packed weights"
    );
    assert!(w2.deltas[0].contains(&1.25));
    assert_eq!(p1.len(), 3);
}

/// Non-WB masks keep `params.color` intact so the GPU reuses kept S1 camera color
/// (`V_KEPT_READ`) on slider drags; only masks adjusting local Temperature or Tint
/// clear `params.color`.
#[test]
fn non_wb_masks_keep_s1_color_cache_while_wb_masks_clear_it() {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::CameraProfile;
    use crate::develop::{
        masks::MaskWeights,
        pipeline::{Source, pixel_params::pixel_params},
        stage_cache::color_recipe,
    };
    use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
    use std::sync::Arc;
    let (w, h) = (16u32, 12u32);
    let metadata = Metadata {
        width: w,
        height: h,
        crop_width: w,
        crop_height: h,
        wb: [1.7, 1., 1.6],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ],
        ..Metadata::default()
    };
    let profile = Arc::new(CameraProfile::camera_matrix_default(&metadata).unwrap());
    let image = CameraImage {
        width: w,
        height: h,
        pixels: vec![[0.2, 0.3, 0.4]; (w * h) as usize].into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let make_recipe = |adjust: LocalAdjust| {
        let mut r = Recipe {
            profile: Some(profile.clone()),
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            adjust,
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.5],
                to: [1.0, 0.5],
            })],
            ..Default::default()
        });
        r
    };
    let exposure_mask = make_recipe(LocalAdjust {
        exposure: 0.75,
        contrast: 0.2,
        ..Default::default()
    });
    let mut params = pixel_params(Source::new(&image), &exposure_mask).expect("supported");
    params.color = Some(color_recipe(&exposure_mask));
    let empty = crate::develop::filters::ResolvedFilters::none();
    let weights = MaskWeights::new(
        vec![[0f32; crate::develop::masks::local::LEN]],
        Arc::new(vec![128u8; (image.width * image.height) as usize]),
    )
    .with_deltas(&exposure_mask.masks, &empty)
    .unwrap();
    assert!(params.set_masks(Source::new(&image), &exposure_mask, Some(&weights)));
    assert!(
        params.color.is_some(),
        "non-WB mask must preserve kept S1 camera color"
    );

    let wb_mask = make_recipe(LocalAdjust {
        temperature: 0.3,
        ..Default::default()
    });
    let mut wb_params = pixel_params(Source::new(&image), &wb_mask).expect("supported");
    wb_params.color = Some(color_recipe(&wb_mask));
    let wb_weights = weights.with_deltas(&wb_mask.masks, &empty).unwrap();
    assert!(wb_params.set_masks(Source::new(&image), &wb_mask, Some(&wb_weights)));
    assert!(
        wb_params.color.is_none(),
        "local WB mask must clear kept S1 camera color"
    );

    let lit_mask = make_recipe(LocalAdjust {
        white_balance: Some(crate::model::masks::MaskWhiteBalance {
            temperature: 3200.,
            tint: 8.,
        }),
        ..Default::default()
    });
    let mut lit_params = pixel_params(Source::new(&image), &lit_mask).expect("supported");
    lit_params.color = Some(color_recipe(&lit_mask));
    let lit_weights = weights.with_deltas(&lit_mask.masks, &empty).unwrap();
    assert!(lit_params.set_masks(Source::new(&image), &lit_mask, Some(&lit_weights)));
    assert!(
        lit_params.color.is_none(),
        "a mask's own light must clear kept S1 camera color"
    );
}

/// GPU batched local Laplacian filter matches the CPU reference (`laplacian_filter_cpu`)
/// for both `laplacian_base` (`sym = false`) and `laplacian_base_sym` (`sym = true`),
/// across even/odd dimensions, flat/degenerate inputs, and buffer growth/reuse.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_local_laplacian_matches_cpu_for_base_and_sym_and_buffer_growth() -> Result<()> {
    use crate::develop::local_tone::laplacian_filter_cpu;
    let mut gpu = Processor::new(&Default::default())?;
    let make_logs = |w: usize, h: usize, span: f32| -> Vec<f32> {
        (0..w * h)
            .map(|i| {
                let x = (i % w) as f32 / w.max(1) as f32;
                let y = (i / w) as f32 / h.max(1) as f32;
                let step = if x > 0.45 && y > 0.3 { 0.65 } else { 0.1 };
                let grad = 0.25 * (x * 13.0).sin() * (y * 9.0).cos();
                -10.0 + (step + grad).clamp(0.0, 1.0) * span
            })
            .collect()
    };
    let cases = [
        // Start small with narrow span, then grow both dimensions and span to exercise
        // buffer reallocation and bind group recreation.
        (64usize, 48usize, 4usize, false, 6.0f32),
        (512, 342, 7, false, 16.0),
        (512, 342, 9, true, 16.0),
        (333, 217, 6, false, 12.0),
        (333, 217, 9, true, 12.0),
        (17, 1, 1, false, 4.0),
        (1, 1, 1, true, 0.0),
    ];
    for (w, h, levels, sym, span) in cases {
        let logs = make_logs(w, h, span);
        let cpu = laplacian_filter_cpu(&logs, w, h, levels, sym);
        let gpu_out = gpu
            .local_laplacian(&logs, w, h, levels, sym)?
            .expect("fits on hardware GPU");
        assert_eq!(gpu_out.len(), cpu.len());
        let max_diff = gpu_out
            .iter()
            .zip(&cpu)
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            max_diff < 1e-4,
            "GPU local_laplacian drifted for {w}x{h} levels={levels} sym={sym}: max_diff={max_diff}"
        );
    }
    Ok(())
}

/// GPU resident preview (`develop.wgsl` + `present.wgsl`) matches the CPU reference
/// across all three post-crop vignette styles (Highlight Priority in S3, Color Priority
/// in S4, Paint Overlay in finish), including Clarity +37/-37, Whites/Blacks, Highlights
/// protection, Edit D geometry, cropped/straightened framing, and 100% region crops.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_resident_vignette_pipeline_matches_cpu() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        color::curve::ToneCurve,
        develop::{PreviewRenderer, quality::Output},
        model::{effects::VignetteStyle, recipe::Recipe},
    };
    let (w, h) = (160u32, 120u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        let fy = y as f32 / h as f32;
        for x in 0..w {
            let fx = x as f32 / w as f32;
            let bar = if ((x / 9) + (y / 7)) % 2 == 0 {
                0.05
            } else {
                0.0
            };
            pixels.push([
                (0.05 + 0.65 * fx + bar).min(0.95),
                (0.06 + 0.55 * fy + bar).min(0.95),
                (0.04 + 0.50 * (1. - fx) + bar).min(0.95),
            ]);
        }
    }
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: Metadata {
            width: w,
            height: h,
            wb: [1.05, 1.0, 0.96],
            daylight_wb: [1.05, 1.0, 0.96],
            matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
            ..Default::default()
        },
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let base = Recipe {
        profile: Some(std::sync::Arc::new(
            CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        )),
        ..Default::default()
    };
    let mut cpu_renderer = PreviewRenderer::default();
    let mut renderer = PreviewRenderer::with_gpu(&Default::default());
    assert!(renderer.gpu().is_some(), "{:?}", renderer.fallback_reason());

    type Case = (&'static str, fn(&mut Recipe));
    let cases: [Case; 8] = [
        ("hp_full_stack", |r| {
            r.exposure = 0.4;
            r.contrast = 0.15;
            r.highlights = -0.60;
            r.shadows = 0.50;
            r.whites = 0.26;
            r.blacks = -0.18;
            r.effects.clarity = 0.37;
            r.effects.dehaze = 0.15;
            r.effects.vignette = -0.34;
            r.effects.vignette_style = VignetteStyle::HighlightPriority;
            r.effects.vignette_highlights = 0.5;
            r.sharpening = 0.6;
        }),
        ("hp_neg_clarity", |r| {
            r.effects.clarity = -0.37;
            r.effects.vignette = -0.50;
            r.effects.vignette_style = VignetteStyle::HighlightPriority;
        }),
        ("hp_edit_d_cropped", |r| {
            r.crop = [0.15, 0.10, 0.85, 0.90];
            r.straighten = 10.0;
            r.effects.clarity = 0.37;
            r.effects.vignette = -0.16;
            r.effects.vignette_midpoint = 0.22;
            r.effects.vignette_feather = 0.76;
            r.effects.vignette_roundness = 0.45;
            r.effects.vignette_style = VignetteStyle::HighlightPriority;
        }),
        ("hp_lighten", |r| {
            r.effects.vignette = 0.60;
            r.effects.vignette_style = VignetteStyle::HighlightPriority;
        }),
        ("cp_darken_scurve", |r| {
            r.contrast = 0.30;
            r.effects.clarity = 0.37;
            r.curve = ToneCurve {
                points: vec![[0., 0.], [0.25, 0.14], [0.75, 0.86], [1., 1.]],
                ..Default::default()
            };
            r.effects.vignette = -0.60;
            r.effects.vignette_highlights = 0.80;
            r.effects.vignette_style = VignetteStyle::ColorPriority;
        }),
        ("cp_lighten", |r| {
            r.contrast = 0.25;
            r.effects.vignette = 0.60;
            r.effects.vignette_style = VignetteStyle::ColorPriority;
        }),
        ("po_darken", |r| {
            r.contrast = 0.30;
            r.effects.clarity = 0.37;
            r.effects.vignette = -0.45;
            r.effects.vignette_style = VignetteStyle::PaintOverlay;
        }),
        ("po_lighten", |r| {
            r.effects.vignette = 0.50;
            r.effects.vignette_style = VignetteStyle::PaintOverlay;
        }),
    ];

    for (name, edit) in &cases {
        let mut r = base.clone();
        edit(&mut r);

        // Exercise resident GPU presentation (`develop.wgsl` + `present.wgsl`) via
        // `render_to` with a `Display` for full view, Fit pyramid, and a bottom-right
        // 100% region crop where the vignette is strong.
        let Output::Pixels(full_ref, _) =
            cpu_renderer.render_to(&im, &r, 0, None, Cancel::NEVER, None)?
        else {
            panic!("{name}: CPU must render pixels");
        };
        let reg = [
            full_ref.width / 2,
            full_ref.height / 2,
            full_ref.width / 2,
            full_ref.height / 2,
        ];
        for (view, max_edge, region) in [
            ("full", 0u32, None),
            ("fit", 80u32, None),
            ("region", 0u32, Some(reg)),
        ] {
            let Output::Pixels(expected, _) =
                cpu_renderer.render_to(&im, &r, max_edge, region, Cancel::NEVER, None)?
            else {
                panic!("{name}/{view}: CPU must render pixels");
            };
            let display = super::Display {
                slot: if region.is_some() {
                    super::Slot::Region
                } else {
                    super::Slot::Whole
                },
                clipping: crate::rendered::ClipOverlay::NONE,
                monitor: None,
                navigator: None,
                thumbnail: None,
                scope: None,
                samples: false,
                pixels: true,
            };
            let Output::Frame(frame) =
                renderer.render_to(&im, &r, max_edge, region, Cancel::NEVER, Some(&display))?
            else {
                panic!(
                    "{name}/{view}: expected GPU resident Output::Frame, fallback={:?}",
                    renderer.fallback_reason()
                );
            };
            assert_eq!(
                (frame.width, frame.height),
                (expected.width, expected.height),
                "{name}/{view}"
            );
            let processor = renderer.gpu().unwrap();
            assert!(
                !processor.resident.as_ref().unwrap().samples.is_empty(),
                "{name}/{view}: expected resident GPU samples"
            );
            let (fw, fh, rgba) = frame.pixels.as_ref().expect("pixels requested");
            assert_eq!((*fw, *fh), (frame.width, frame.height), "{name}/{view}");
            let expected_rgb = expected.rgb8();
            let mut max_lsb = 0u8;
            for (gpu_px, cpu_px) in rgba
                .as_chunks::<4>()
                .0
                .iter()
                .zip(expected_rgb.as_chunks::<3>().0)
            {
                assert_eq!(gpu_px[3], 255, "{name}/{view}: alpha");
                for c in 0..3 {
                    max_lsb = max_lsb.max(gpu_px[c].abs_diff(cpu_px[c]));
                }
            }
            assert!(
                max_lsb <= 2,
                "{name}/{view}: GPU resident presentation drifted from CPU (max_lsb={max_lsb})"
            );
        }
    }
    Ok(())
}

#[test]
fn mask_color_grading_keeps_s1_camera_color_and_sets_mask_grades() {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::CameraProfile;
    use crate::develop::pipeline::{
        Source,
        pixel_params::{pixel_params, slot},
    };
    use crate::develop::stage_cache::color_recipe;
    use crate::model::{
        color_grading::ColorGrading,
        masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
        recipe::Recipe,
    };
    use std::sync::Arc;
    let metadata = Metadata {
        width: 32,
        height: 24,
        wb: [1., 1., 1.],
        daylight_wb: [1., 1., 1.],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let profile = Arc::new(CameraProfile::camera_matrix_default(&metadata).unwrap());
    let image = CameraImage {
        width: 32,
        height: 24,
        pixels: vec![[0.2, 0.3, 0.4]; 32 * 24].into(),
        metadata,
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let mut r = Recipe {
        profile: Some(profile),
        ..Default::default()
    };
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0., 0.5],
            to: [1., 0.5],
        })],
        adjust: LocalAdjust {
            grading: ColorGrading {
                shadows: [210. / 360., 0.5, -0.1],
                ..Default::default()
            },
            ..Default::default()
        },
        ..Default::default()
    });
    let mut params = pixel_params(Source::new(&image), &r).expect("supported");
    assert_eq!(params.get(slot::MASK_GRADES)[0], -1.);
    params.color = Some(color_recipe(&r));
    let empty = crate::develop::filters::ResolvedFilters::none();
    let weights = crate::develop::masks::Weigher::new(
        &image,
        &r.masks,
        crate::develop::masks::Selection::Active(&empty),
    )
    .unwrap()
    .weights(
        &image,
        &r,
        &crate::develop::Geometry::new(&image, &r, 0),
        [0, 0, 32, 24],
        None,
    );
    assert!(params.set_masks(Source::new(&image), &r, Some(&weights)));
    assert!(
        params.get(slot::MASK_GRADES)[0] >= 0.,
        "expected MASK_GRADES offset to be installed"
    );
    assert!(
        params.color.is_some(),
        "mask Color Grading must not clear kept S1 camera color"
    );
}

#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_matches_cpu_mask_color_grading_and_point_color() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::camera_profiles::CameraProfile;
    use crate::develop::{
        Geometry,
        masks::{Selection, Weigher},
        pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
    };
    use crate::model::{
        color_grading::ColorGrading,
        masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape},
        point_color::PointColor,
        recipe::Recipe,
    };
    use std::sync::Arc;
    let (w, h) = (96u32, 64u32);
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1., 1., 1.],
        daylight_wb: [1., 1., 1.],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let pixels: Vec<[f32; 3]> = (0..w * h)
        .map(|i| {
            let x = (i % w) as f32 / w as f32;
            let y = (i / w) as f32 / h as f32;
            let base = 0.01 + 0.9 * y;
            [
                base * (0.4 + 0.6 * x),
                base * (0.7 + 0.3 * (1. - x)),
                base * (1.0 - 0.5 * x),
            ]
        })
        .collect();
    let image = CameraImage {
        width: w,
        height: h,
        pixels: pixels.clone().into(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: w,
        height: h,
        pixels,
        positions: (0..w * h)
            .map(|i| [(i % w) as f32, (i / w) as f32])
            .collect(),
    });
    let base = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&metadata).unwrap(),
        )),
        sharpening: 0.,
        ..Default::default()
    };
    let grad = |from, to| MaskComponent::new(MaskShape::Linear { from, to });
    let empty = crate::develop::filters::ResolvedFilters::none();
    let mut gpu = Processor::new(&Default::default())?;
    let source = Source::new(&image);

    let swatch = |source, shift, variance| PointColor {
        shift,
        variance,
        ..PointColor::sampled(source)
    };
    let swatches = [
        swatch([1.5, 0.3, 0.3], [0.6, 0.5, -0.4], 0.3),
        swatch([0.5, 0.4, 0.5], [-0.7, -0.6, 0.5], -0.5),
    ];
    let point_mask = |list: &[PointColor], amount| MaskGroup {
        components: vec![grad([0.1, 0.5], [0.9, 0.5])],
        amount,
        point_colors: list.to_vec(),
        ..Default::default()
    };
    let cases: [(&str, Recipe); 13] = [
        // 1. Single mask with V_COLOR == false (no global color adjustments).
        ("single-no-global-color", {
            let mut r = base.clone();
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                adjust: LocalAdjust {
                    grading: ColorGrading {
                        shadows: [210. / 360., 0.5, -0.2],
                        midtones: [35. / 360., 0.3, 0.1],
                        highlights: [50. / 360., 0.4, 0.15],
                        global: [0., 0., -0.05],
                        blending: 0.7,
                        balance: -0.25,
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 2. Multi-mask sequential + mixed ungraded middle mask.
        ("multi-mask-mixed", {
            let mut r = base.clone();
            r.masks = vec![
                MaskGroup {
                    components: vec![grad([0., 0.2], [1., 0.8])],
                    adjust: LocalAdjust {
                        grading: ColorGrading {
                            shadows: [220. / 360., 0.7, -0.3],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                },
                MaskGroup {
                    components: vec![grad([0.5, 0.], [0.5, 1.])],
                    adjust: LocalAdjust {
                        exposure: 0.3,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                MaskGroup {
                    components: vec![grad([1., 0.2], [0., 0.8])],
                    adjust: LocalAdjust {
                        grading: ColorGrading {
                            highlights: [45. / 360., 0.6, 0.2],
                            ..Default::default()
                        },
                        ..Default::default()
                    },
                    ..Default::default()
                },
            ];
            r
        }),
        // 3. Amount = 0.5
        ("amount-50", {
            let mut r = base.clone();
            r.masks.push(MaskGroup {
                components: vec![grad([0.2, 0.5], [0.8, 0.5])],
                amount: 0.5,
                adjust: LocalAdjust {
                    grading: ColorGrading {
                        shadows: [210. / 360., 0.8, -0.4],
                        highlights: [40. / 360., 0.6, 0.3],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 4. Amount = 2.0 (extrapolation + clamp before weight)
        ("amount-200", {
            let mut r = base.clone();
            r.masks.push(MaskGroup {
                components: vec![grad([0.2, 0.5], [0.8, 0.5])],
                amount: 2.0,
                adjust: LocalAdjust {
                    grading: ColorGrading {
                        shadows: [210. / 360., 0.9, -0.7],
                        highlights: [40. / 360., 0.6, 0.3],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 5. Black & White without global grading.
        ("bw-without-global-grade", {
            let mut r = base.clone();
            r.effects.monochrome = true;
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                adjust: LocalAdjust {
                    grading: ColorGrading {
                        shadows: [210. / 360., 0.6, -0.1],
                        highlights: [45. / 360., 0.5, 0.1],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 6. LocalSaturation = -1.0 + Mask Color Grading.
        ("local-sat-minus-100", {
            let mut r = base.clone();
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                adjust: LocalAdjust {
                    saturation: -1.0,
                    grading: ColorGrading {
                        midtones: [210. / 360., 0.7, 0.],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 7. Global Color Grading + Mask Color Grading together.
        ("after-global-grading", {
            let mut r = base.clone();
            r.grading[0] = [30. / 360., 0.4, 0.];
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                adjust: LocalAdjust {
                    grading: ColorGrading {
                        highlights: [210. / 360., 0.6, -0.1],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // 8. Look RGBTable -> LocalSaturation = -1.0 -> Mask Color Grading.
        ("rgb-table-local-sat-and-grading", {
            let mut r = base.clone();
            let profile = crate::camera_profiles::CameraProfile::creative_for_test(&image.metadata)
                .with_test_rgb_tables()
                .remove(0);
            r.profile = Some(Arc::new(profile));
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                adjust: LocalAdjust {
                    saturation: -1.0,
                    grading: ColorGrading {
                        midtones: [210. / 360., 0.7, 0.],
                        ..Default::default()
                    },
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
        // Masks' Point Color alone, without any global color adjustment.
        ("point-color-alone", {
            let mut r = base.clone();
            r.masks = vec![point_mask(&swatches[..1], 1.)];
            r
        }),
        // After the photo's own swatches, several masks in order, one without any.
        ("point-color-after-global", {
            let mut r = base.clone();
            r.point_colors = vec![swatches[0]];
            r.masks = vec![
                point_mask(&swatches, 2.),
                MaskGroup {
                    components: vec![grad([0.5, 0.], [0.5, 1.])],
                    adjust: LocalAdjust {
                        exposure: 0.3,
                        ..Default::default()
                    },
                    ..Default::default()
                },
                point_mask(&swatches[1..], 0.5),
            ];
            r
        }),
        ("point-color-black-and-white", {
            let mut r = base.clone();
            r.effects.monochrome = true;
            r.masks = vec![point_mask(&swatches, 1.)];
            r
        }),
        // Visualize Range grays the pixels no mask reaches too.
        ("point-color-visualized", {
            let mut r = base.clone();
            let shown = crate::model::point_color::visualize_range(&swatches, 1).unwrap();
            r.masks = vec![MaskGroup {
                components: vec![grad([0.3, 0.5], [0.6, 0.5])],
                ..point_mask(&shown, 1.)
            }];
            r
        }),
        // 9. Feathered SDR Mask Hue at Amount = 2.0 (caps coverage * amount per mask on CPU and GPU).
        ("hue-amount-200-partial-coverage", {
            let mut r = base.clone();
            r.masks.push(MaskGroup {
                components: vec![grad([0.1, 0.5], [0.9, 0.5])],
                amount: 2.0,
                adjust: LocalAdjust {
                    hue: 30.,
                    ..Default::default()
                },
                ..Default::default()
            });
            r
        }),
    ];

    let g = Geometry::new(&image, &base, 0);
    for (name, r) in &cases {
        let weights = Weigher::new(&image, &r.masks, Selection::Active(&empty))
            .unwrap()
            .weights(&image, r, &g, [0, 0, w, h], None);
        let mut params = pixel_params(source, r).expect("supported");
        assert!(params.set_masks(source, r, Some(&weights)), "{name}");
        let expected = develop_samples(source, r, &samples, Cancel::NEVER, Some(&weights))?;
        let actual = gpu.develop(&samples, &params, Cancel::NEVER)?;
        let max = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            .fold(0f32, f32::max);
        assert!(
            max < 2e-5,
            "{name}: GPU mask Color Grading drifted from CPU (max={max})"
        );
    }

    // Also verify multi-band GPU export matches CPU export for mask Color Grading
    // without silently falling back to CPU.
    let export_recipe = cases[1].1.checked().unwrap();
    let cpu_export = crate::develop::render_export(
        &image,
        &export_recipe,
        None,
        0,
        crate::color::OutputSpace::Srgb,
        Cancel::NEVER,
    )?;
    let backend = crate::develop::gpu::ExportBackend::auto();
    backend.set_band_height_override(Some(16));
    let (gpu_export, _) = backend.render_export_with_filters(
        &image,
        &export_recipe,
        None,
        0,
        crate::color::OutputSpace::Srgb,
        crate::develop::ExportFormat::F32,
        &empty,
        Cancel::NEVER,
    )?;
    let status = backend.status();
    assert_eq!(
        status.gpu_renders, 1,
        "expected GPU export path to run (status={status:?})"
    );
    assert_eq!(
        status.cpu_renders, 0,
        "GPU export unexpectedly fell back to CPU (status={status:?})"
    );
    let max_export = gpu_export
        .pixels()
        .iter()
        .flatten()
        .zip(cpu_export.pixels().iter().flatten())
        .map(|(a, b)| (a - b).abs())
        .fold(0f32, f32::max);
    assert!(
        max_export < 2e-5,
        "GPU banded export drifted from CPU for mask Color Grading (max={max_export})"
    );
    Ok(())
}

/// GPU parity for local mask curves across master S-curve, Refine Saturation 0/50/100,
/// RGB channel curves, Amount 0.5/1.5/2.0, B&W + local RedCurve, feathered gradient
/// blending, uncurved pixels, and overlapping masks.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_local_mask_curves_match_cpu() -> Result<()> {
    use crate::camera_data::{CameraImage, Metadata};
    use crate::color::curve::ToneCurve;
    use crate::model::masks::{LocalCurves, MaskComponent, MaskGroup, MaskShape};

    let (w, h) = (48u32, 32u32);
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let u = (x as f32 + 0.5) / w as f32;
            let v = (y as f32 + 0.5) / h as f32;
            pixels.push([
                0.04 + 0.48 * u,
                0.03 + 0.36 * v,
                0.02 + 0.30 * (1. - u * 0.6),
            ]);
        }
    }
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let im = CameraImage {
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let profile = std::sync::Arc::new(crate::camera_profiles::CameraProfile::embedded(&metadata));
    let base = Recipe {
        profile: Some(profile),
        sharpening: 0.,
        ..Default::default()
    };
    let s_curve = ToneCurve {
        points: vec![[0., 0.], [0.25, 0.14], [0.75, 0.86], [1., 1.]],
        ..Default::default()
    };
    let lift_red = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.72], [1., 1.]],
        ..Default::default()
    };
    let drop_blue = ToneCurve {
        points: vec![[0., 0.], [0.5, 0.32], [1., 1.]],
        ..Default::default()
    };
    let grad = |from, to| MaskComponent::new(MaskShape::Linear { from, to });

    let mut cases: Vec<(&str, Recipe)> = Vec::new();
    for (name, refine) in [("refine0", 0.0f32), ("refine50", 0.5), ("refine100", 1.0)] {
        let mut r = base.clone();
        let lc = LocalCurves {
            master: s_curve.clone(),
            refine_saturation: refine,
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            components: vec![grad([0.1, 0.5], [0.9, 0.5])],
            curves: lc,
            ..Default::default()
        });
        cases.push((name, r));
    }
    for (name, amount) in [("amount05", 0.5f32), ("amount15", 1.5), ("amount20", 2.0)] {
        let mut r = base.clone();
        let lc = LocalCurves {
            master: s_curve.clone(),
            channels: [lift_red.clone(), ToneCurve::default(), drop_blue.clone()],
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            components: vec![grad([0.15, 0.5], [0.7, 0.5])],
            amount,
            curves: lc,
            ..Default::default()
        });
        cases.push((name, r));
    }
    // B&W + local RedCurve
    {
        let mut r = base.clone();
        r.effects.monochrome = true;
        let lc = LocalCurves {
            channels: [lift_red.clone(), ToneCurve::default(), ToneCurve::default()],
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            components: vec![grad([0.0, 0.5], [0.8, 0.5])],
            curves: lc,
            ..Default::default()
        });
        cases.push(("bw_red_curve", r));
    }
    // Overlapping masks with both uncurved and double-curved pixels
    {
        let mut r = base.clone();
        let lc1 = LocalCurves {
            master: s_curve.clone(),
            refine_saturation: 0.25,
            ..Default::default()
        };
        let lc2 = LocalCurves {
            channels: [lift_red.clone(), drop_blue, ToneCurve::default()],
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            components: vec![grad([0.0, 0.5], [0.6, 0.5])],
            curves: lc1,
            ..Default::default()
        });
        r.masks.push(MaskGroup {
            components: vec![grad([0.3, 0.5], [0.85, 0.5])],
            amount: 1.4,
            curves: lc2,
            ..Default::default()
        });
        cases.push(("overlapping_curves", r));
    }
    // Single feathered mask combining Point Curves + Color Grading (color & B&W)
    // and interleaved two-mask curve + grade composition.
    let mask_grade = crate::model::color_grading::ColorGrading {
        shadows: [210. / 360., 0.8, -0.4],
        highlights: [40. / 360., 0.8, 0.4],
        ..Default::default()
    };
    for (name, monochrome) in [
        ("combined_curve_and_grade", false),
        ("bw_combined_curve_and_grade", true),
    ] {
        let mut r = base.clone();
        r.effects.monochrome = monochrome;
        r.masks.push(MaskGroup {
            components: vec![grad([0.1, 0.5], [0.9, 0.5])],
            adjust: crate::model::masks::LocalAdjust {
                grading: mask_grade,
                ..Default::default()
            },
            curves: LocalCurves {
                master: s_curve.clone(),
                channels: [lift_red.clone(), ToneCurve::default(), ToneCurve::default()],
                ..Default::default()
            },
            ..Default::default()
        });
        cases.push((name, r));
    }
    // Mask Blacks on GPU vs CPU: negative/positive, Amount > 100%, overlapping masks,
    // V_COLOR == false, B&W, and combined with global Color Grading and Mask Point Curves.
    for (name, blacks, amount, monochrome, with_grade) in [
        ("blacks_m50", -0.5f32, 1.0f32, false, false),
        ("blacks_p50", 0.5, 1.0, false, false),
        ("blacks_m100_a15", -1.0, 1.5, false, false),
        ("blacks_bw_m50", -0.5, 1.0, true, false),
        ("blacks_with_grade_and_curve", -0.5, 1.0, false, true),
    ] {
        let mut r = base.clone();
        r.effects.monochrome = monochrome;
        if with_grade {
            r.grading[0] = [210. / 360., 0.5, -0.2];
            r.grading[2] = [40. / 360., 0.5, 0.2];
        }
        r.masks.push(MaskGroup {
            components: vec![grad([0.1, 0.5], [0.9, 0.5])],
            amount,
            adjust: crate::model::masks::LocalAdjust {
                blacks,
                ..Default::default()
            },
            curves: if with_grade {
                LocalCurves {
                    master: s_curve.clone(),
                    ..Default::default()
                }
            } else {
                LocalCurves::default()
            },
            ..Default::default()
        });
        cases.push((name, r));
    }
    // Overlapping Mask Blacks masks summing past |s| = 2.0 (exercising multi-mask
    // `delta[L_BLACKS]` accumulation and the `a > 2.0` continuation branch on GPU).
    {
        let mut r = base.clone();
        for (from, to) in [([0.0, 0.5], [0.75, 0.5]), ([0.25, 0.5], [1.0, 0.5])] {
            r.masks.push(MaskGroup {
                components: vec![grad(from, to)],
                amount: 1.5,
                adjust: crate::model::masks::LocalAdjust {
                    blacks: -1.0,
                    ..Default::default()
                },
                ..Default::default()
            });
        }
        cases.push(("blacks_overlapping_over_2", r));
    }
    {
        let mut r = base;
        r.masks.push(MaskGroup {
            components: vec![grad([0.0, 0.5], [0.7, 0.5])],
            curves: LocalCurves {
                master: s_curve,
                ..Default::default()
            },
            ..Default::default()
        });
        r.masks.push(MaskGroup {
            components: vec![grad([0.2, 0.5], [0.9, 0.5])],
            adjust: crate::model::masks::LocalAdjust {
                grading: mask_grade,
                ..Default::default()
            },
            ..Default::default()
        });
        cases.push(("interleaved_curve_then_grade", r));
    }

    let mut gpu = crate::develop::PreviewRenderer::with_gpu(&Default::default());
    assert!(gpu.gpu().is_some(), "expected hardware GPU adapter");
    let mut cpu = crate::develop::PreviewRenderer::default();
    for (name, r) in cases {
        let out_cpu = cpu.render(&im, &r, 0, None, Cancel::NEVER)?;
        let out_gpu = gpu.render(&im, &r, 0, None, Cancel::NEVER)?;
        assert!(
            gpu.fallback_reason().is_none(),
            "{name}: GPU fell back to CPU: {:?}",
            gpu.fallback_reason()
        );
        let max_diff = out_cpu
            .pixels
            .iter()
            .zip(&out_gpu.pixels)
            .flat_map(|(a, b)| (0..3).map(move |c| (a[c] - b[c]).abs()))
            .fold(0f32, f32::max);
        assert!(
            max_diff < 2e-4,
            "{name}: GPU/CPU local curve parity exceeded tolerance: max_diff={max_diff}"
        );
    }
    Ok(())
}

/// Masks with lights of their own (`masks::light`), alone, overlapping and beside
/// relative ones, render as the CPU's.
#[test]
#[ignore = "Requires a hardware compute adapter; run explicitly on supported machines"]
fn gpu_mask_lights_match_cpu() -> Result<()> {
    use crate::{
        camera_data::{CameraImage, Metadata},
        camera_profiles::CameraProfile,
        develop::{
            masks::{MaskWeights, local::LocalDeltas},
            pipeline::{Samples, Source, develop_samples, pixel_params::pixel_params},
        },
        model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape, MaskWhiteBalance},
    };
    use std::sync::Arc;
    let (w, h) = (64u32, 48u32);
    let n = (w * h) as usize;
    let metadata = Metadata {
        width: w,
        height: h,
        crop_width: w,
        crop_height: h,
        wb: [1.7, 1., 1.6],
        cam_xyz: [
            [1.1434, -0.4948, -0.121],
            [-0.3746, 1.2042, 0.1903],
            [-0.0666, 0.1479, 0.52],
        ],
        ..Default::default()
    };
    let image = CameraImage {
        width: w,
        height: h,
        pixels: (0..n)
            .map(|i| {
                let t = i as f32 / n as f32;
                [
                    0.02 + 0.3 * t,
                    0.25 - 0.2 * t,
                    0.05 + 0.2 * (t * 9.).sin().abs(),
                ]
            })
            .collect::<Vec<_>>()
            .into(),
        metadata: metadata.clone(),
        recovered: Default::default(),
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let samples = Arc::new(Samples {
        width: w,
        height: h,
        pixels: image.pixels.to_vec(),
        positions: (0..n)
            .map(|i| [(i as u32 % w) as f32, (i as u32 / w) as f32])
            .collect(),
    });
    let light = |temperature, tint| LocalAdjust {
        white_balance: Some(MaskWhiteBalance { temperature, tint }),
        ..Default::default()
    };
    let relative = LocalAdjust {
        temperature: 0.4,
        tint: -0.2,
        shadows: 0.5,
        ..Default::default()
    };
    let mut gpu = Processor::new(&Default::default())?;
    let cancel = AtomicBool::new(false);
    let source = Source::new(&image);
    let matrix_only = CameraProfile::camera_matrix_default(&metadata).unwrap();
    // Two HueSatMaps, which a mask's light blends its own way.
    let tables = matrix_only.clone().with_test_tables();
    for (profile, adjust) in [&matrix_only, &tables].into_iter().flat_map(|profile| {
        [
            vec![light(3200., 8.)],
            vec![light(3200., 8.), light(8000., -5.)],
            vec![relative, light(3200., 8.)],
        ]
        .map(|adjust| (profile, adjust))
    }) {
        let mut recipe = Recipe {
            profile: Some(Arc::new(profile.clone())),
            temperature: 5500.,
            ..Default::default()
        };
        recipe.update_wb(&metadata);
        recipe.masks = adjust
            .iter()
            .map(|a| MaskGroup {
                adjust: *a,
                // An active mask, so that Shadows has its map; the weights below are
                // the test's own.
                components: vec![MaskComponent::new(MaskShape::Linear {
                    from: [0., 0.5],
                    to: [1., 0.5],
                })],
                ..Default::default()
            })
            .collect();
        let groups = adjust.len();
        let weights = MaskWeights::new(
            adjust.iter().map(|a| a.delta(1.)).collect(),
            Arc::new(
                (0..n * groups)
                    .map(|i| ((i / groups * 7 + i % groups * 90) % 256) as u8)
                    .collect(),
            ),
        );
        let mut params = pixel_params(source, &recipe).expect("supported recipe");
        assert!(params.set_masks(source, &recipe, Some(&weights)));
        let expected = develop_samples(
            source,
            &recipe,
            &samples,
            Cancel::new(&cancel),
            Some(&weights),
        )?;
        let actual = gpu.develop(&samples, &params, Cancel::new(&cancel))?;
        let max = actual
            .pixels
            .iter()
            .flatten()
            .zip(expected.pixels.iter().flatten())
            .map(|(a, b)| (a - b).abs())
            // `f32::max` would pass over a NaN.
            .fold(0., |max, d| {
                if d.is_nan() {
                    f32::INFINITY
                } else {
                    max.max(d)
                }
            });
        assert!(max < 1e-4, "{adjust:?}: max {max}");
    }
    Ok(())
}
