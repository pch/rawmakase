//! End-to-end GPU vs CPU parity, dual-plane judging, HDR, banded export, and GPU fault
//! isolation tests running real `naga`-hardened WGSL shaders on hardware GPU backends.
use rawmakase_cancel::Cancel;
use rawmakase_engine::develop::filters::{
    CpuApplyArgs, CpuFilterKernel, FilterFault, FilterPassKind as EnginePassKind, MaskBlend,
    ResolvedFilter, ResolvedFilters, ResolvedPass, eff_div_and_reach,
};
use rawmakase_engine::develop::gpu::{Display, ExportBackend, Options, Slot};
use rawmakase_engine::develop::quality::Output;
use rawmakase_engine::develop::{
    ExportFormat, PreviewRenderer, render_export_with_filters, render_hdr_with_filters,
};
use rawmakase_extension_protocol::manifest::{
    Filter, FilterParam, FilterParamControl, FilterPass, FilterPassKind, FilterScope, FilterStage,
    MaskBlend as ProtoMaskBlend,
};
use rawmakase_filter_kernel::resample::{downsample_mask, downsample_rgba, upsample_rgba};
use rawmakase_filter_runtime::wgsl::compile_filter_wgsl;
use rawmakase_model::camera_data::{CameraImage, Metadata};
use rawmakase_model::color::OutputSpace;
use rawmakase_model::model::filters::FilterStage as ModelStage;
use rawmakase_model::model::masks::{MaskComponent, MaskGroup, MaskOp, MaskShape};
use rawmakase_model::model::recipe::Recipe;
use rawmakase_model::rendered::ClipOverlay;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

fn synthetic_profiled_photo(w: u32, h: u32, peak: f32) -> (CameraImage, Recipe) {
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            let fx = x as f32 / (w.max(1) as f32);
            let fy = y as f32 / (h.max(1) as f32);
            // Rich spatial gradient + high-frequency edge + bright highlight region for HDR
            let edge = if x > w / 2 { 0.45 } else { 0.12 };
            let r = (0.08 + edge + 0.35 * fx) * peak;
            let g = (0.06 + 0.30 * fy + 0.15 * fx) * peak;
            let b = (0.05 + 0.25 * (1.0 - fx) + 0.20 * fy) * peak;
            pixels.push([r, g, b]);
        }
    }
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.0; 3],
        daylight_wb: [1.0; 3],
        matrix: [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        ..Default::default()
    };
    let image = CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.0,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    };
    let recipe = Recipe {
        profile: Some(Arc::new(
            rawmakase_model::camera_profiles::CameraProfile::embedded(&image.metadata),
        )),
        ..Default::default()
    };
    (image, recipe)
}

fn gain_manifest(id: &str, stage: FilterStage, hdr: bool) -> Filter {
    Filter {
        id: id.into(),
        name: id.into(),
        description: None,
        stage,
        scope: FilterScope::Both,
        mask_blend: Some(ProtoMaskBlend::Auto),
        hdr,
        params_version: 1,
        kind: Some(FilterPassKind::Point),
        reach: None,
        entry: None,
        gpu: "f.wgsl".into(),
        cpu: "f.wasm".into(),
        buffers: Vec::new(),
        passes: Vec::new(),
        params: vec![FilterParam {
            id: "gain".into(),
            name: "Gain".into(),
            help: None,
            control: FilterParamControl::Slider([0.0, 4.0]),
            default: serde_json::json!(1.0),
            step: Some(0.01),
            unit: None,
            centred: false,
            section: None,
            visible_when: None,
        }],
    }
}

struct GainCpu;
impl CpuFilterKernel for GainCpu {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        let gain = f32::from_le_bytes(args.params_bytes[0..4].try_into().unwrap());
        let n = args.width * args.height;
        let mut out = vec![0.0f32; n * 4];
        for i in 0..n {
            let sr = args.src[i * 4];
            let sg = args.src[i * 4 + 1];
            let sb = args.src[i * 4 + 2];
            let dr = sr * gain;
            let dg = sg * (1.0 + (gain - 1.0) * 0.5);
            let db = sb * (1.0 / gain.max(0.25));
            let t = if let Some(m) = args.mask {
                (m[i] * args.mask_amount.min(1.0)).clamp(0.0, 1.0)
            } else {
                1.0
            };
            out[i * 4] = sr + (dr - sr) * t;
            out[i * 4 + 1] = sg + (dg - sg) * t;
            out[i * 4 + 2] = sb + (db - sb) * t;
            out[i * 4 + 3] = 1.0;
        }
        Ok(out)
    }
}

fn gain_resolved_filter(
    id: &str,
    stage: ModelStage,
    gain: f32,
    mask_group: Option<usize>,
    hdr: bool,
    digest_byte: u8,
) -> ResolvedFilter {
    let proto_stage = match stage {
        ModelStage::Display => FilterStage::Display,
        ModelStage::Finish => FilterStage::Finish,
    };
    let manifest = gain_manifest(id, proto_stage, hdr);
    let wgsl = r#"
fn apply(pos: vec2<u32>) -> vec4<f32> {
    let c = sample_in0(0, 0);
    return vec4<f32>(
        c.r * p.gain,
        c.g * (1.0 + (p.gain - 1.0) * 0.5),
        c.b * (1.0 / max(p.gain, 0.25)),
        1.0,
    );
}
"#;
    let gpu = Arc::new(compile_filter_wgsl(&manifest, wgsl).expect("compile gain wgsl"));
    let mut params_bytes = vec![0u8; 16];
    params_bytes[0..4].copy_from_slice(&gain.to_le_bytes());
    ResolvedFilter {
        instance_id: format!("inst-{id}"),
        extension_id: "dev.test.gpu".into(),
        filter_id: id.into(),
        filter_name: id.into(),
        stage,
        mask_group,
        mask_amount: 1.0,
        mask_blend: MaskBlend::Auto,
        seed: 7,
        hdr,
        content_digest: [digest_byte; 32],
        num_buffers: 0,
        passes: vec![ResolvedPass {
            kind: EnginePassKind::Point,
            reach: 0,
            scale_div: 1,
            inputs: vec![0],
            output: usize::MAX,
        }],
        params_bytes: Arc::from(params_bytes),
        cpu: Arc::new(GainCpu),
        gpu,
        gpu_disabled: false,
    }
}

/// 3-pass separable downsampled (`scale-div = 2`) masked kernel-blend filter:
/// pass 0 (`blur_h`, div 2, reach 2) -> pass 1 (`blur_v`, div 2, reach 2) -> pass 2 (`blend`, div 1).
struct SeparableBlurCpu;
impl CpuFilterKernel for SeparableBlurCpu {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        let mix_amt = f32::from_le_bytes(args.params_bytes[0..4].try_into().unwrap());
        let (eff_div, active_reach) = eff_div_and_reach(2, 2, args.render_scale);
        let (ds_src, dw, dh) = if eff_div > 1 {
            downsample_rgba(args.src, args.width, args.height, eff_div as usize)
        } else {
            (args.src.to_vec(), args.width, args.height)
        };
        let ds_mask = args.mask.map(|m| {
            if eff_div > 1 {
                downsample_mask(m, args.width, args.height, eff_div as usize).0
            } else {
                m.to_vec()
            }
        });
        let r = active_reach as isize;
        // Pass 0: horizontal box average (mask-weighted when masked)
        let mut h_buf = vec![0.0f32; dw * dh * 4];
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for dx in -r..=r {
                    let sx = (x as isize + dx).clamp(0, dw as isize - 1) as usize;
                    let idx = y * dw + sx;
                    let w = ds_mask.as_ref().map_or(1.0, |m| m[idx]);
                    for c in 0..3 {
                        acc[c] += ds_src[idx * 4 + c] * w;
                    }
                    wsum += w;
                }
                let o = (y * dw + x) * 4;
                if wsum > 1e-5 {
                    for c in 0..3 {
                        h_buf[o + c] = acc[c] / wsum;
                    }
                } else {
                    h_buf[o..(o + 3)].copy_from_slice(&ds_src[o..(o + 3)]);
                }
                h_buf[o + 3] = 1.0;
            }
        }
        // Pass 1: vertical box average (mask-weighted when masked)
        let mut v_buf = vec![0.0f32; dw * dh * 4];
        for y in 0..dh {
            for x in 0..dw {
                let mut acc = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for dy in -r..=r {
                    let sy = (y as isize + dy).clamp(0, dh as isize - 1) as usize;
                    let idx = sy * dw + x;
                    let w = ds_mask.as_ref().map_or(1.0, |m| m[idx]);
                    for c in 0..3 {
                        acc[c] += h_buf[idx * 4 + c] * w;
                    }
                    wsum += w;
                }
                let o = (y * dw + x) * 4;
                if wsum > 1e-5 {
                    for c in 0..3 {
                        v_buf[o + c] = acc[c] / wsum;
                    }
                } else {
                    v_buf[o..(o + 3)].copy_from_slice(&h_buf[o..(o + 3)]);
                }
                v_buf[o + 3] = 1.0;
            }
        }
        // Pass 2: upsample to div 1 and blend using full-res mask
        let up = if eff_div > 1 {
            upsample_rgba(&v_buf, dw, dh, args.width, args.height, eff_div as usize)
        } else {
            v_buf
        };
        let mut out = vec![0.0f32; args.width * args.height * 4];
        for i in 0..args.width * args.height {
            let m = args.mask.map_or(1.0, |m| m[i]);
            let t = (mix_amt * m * args.mask_amount).clamp(0.0, 1.0);
            for c in 0..3 {
                out[i * 4 + c] = args.src[i * 4 + c] * (1.0 - t) + up[i * 4 + c] * t;
            }
            out[i * 4 + 3] = 1.0;
        }
        Ok(out)
    }
}

fn separable_blur_resolved(
    stage: ModelStage,
    mix_amt: f32,
    mask_group: Option<usize>,
    digest_byte: u8,
) -> ResolvedFilter {
    let manifest = Filter {
        id: "sep-blur".into(),
        name: "Separable Blur".into(),
        description: None,
        stage: match stage {
            ModelStage::Display => FilterStage::Display,
            ModelStage::Finish => FilterStage::Finish,
        },
        scope: FilterScope::Both,
        mask_blend: Some(ProtoMaskBlend::Kernel),
        hdr: true,
        params_version: 1,
        kind: None,
        reach: None,
        entry: None,
        gpu: "blur.wgsl".into(),
        cpu: "blur.wasm".into(),
        buffers: vec!["h".into(), "v".into()],
        passes: vec![
            FilterPass {
                entry: "blur_h".into(),
                kind: FilterPassKind::Horizontal,
                reach: 2,
                scale_div: 2,
                inputs: vec!["src".into()],
                output: "h".into(),
            },
            FilterPass {
                entry: "blur_v".into(),
                kind: FilterPassKind::Vertical,
                reach: 2,
                scale_div: 2,
                inputs: vec!["h".into()],
                output: "v".into(),
            },
            FilterPass {
                entry: "blend".into(),
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec!["src".into(), "v".into()],
                output: "dst".into(),
            },
        ],
        params: vec![FilterParam {
            id: "strength".into(),
            name: "Strength".into(),
            help: None,
            control: FilterParamControl::Slider([0.0, 1.0]),
            default: serde_json::json!(0.5),
            step: Some(0.01),
            unit: None,
            centred: false,
            section: None,
            visible_when: None,
        }],
    };
    let wgsl = r#"
fn blur_h(pos: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_x);
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dx = -r; dx <= r; dx++) {
        let w = sample_mask(dx, 0);
        acc += sample_in0(dx, 0).rgb * w;
        wsum += w;
    }
    if wsum > 1e-5 {
        return vec4<f32>(acc / wsum, 1.0);
    }
    return sample_in0(0, 0);
}

fn blur_v(pos: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_y);
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dy = -r; dy <= r; dy++) {
        let w = sample_mask(0, dy);
        acc += sample_in0(0, dy).rgb * w;
        wsum += w;
    }
    if wsum > 1e-5 {
        return vec4<f32>(acc / wsum, 1.0);
    }
    return sample_in0(0, 0);
}

fn blend(pos: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let blurred = sample_in1(0, 0).rgb;
    let m = sample_mask(0, 0);
    let t = clamp(p.strength * m * ctx.mask_amount, 0.0, 1.0);
    return vec4<f32>(mix(src, blurred, t), 1.0);
}
"#;
    let gpu = Arc::new(compile_filter_wgsl(&manifest, wgsl).expect("compile blur wgsl"));
    let mut params_bytes = vec![0u8; 16];
    params_bytes[0..4].copy_from_slice(&mix_amt.to_le_bytes());
    ResolvedFilter {
        instance_id: "inst-sep-blur".into(),
        extension_id: "dev.test.gpu".into(),
        filter_id: "sep-blur".into(),
        filter_name: "Separable Blur".into(),
        stage,
        mask_group,
        mask_amount: 1.0,
        mask_blend: MaskBlend::Kernel,
        seed: 19,
        hdr: true,
        content_digest: [digest_byte; 32],
        num_buffers: 2,
        passes: vec![
            ResolvedPass {
                kind: EnginePassKind::Horizontal,
                reach: 2,
                scale_div: 2,
                inputs: vec![0],
                output: 1,
            },
            ResolvedPass {
                kind: EnginePassKind::Vertical,
                reach: 2,
                scale_div: 2,
                inputs: vec![1],
                output: 2,
            },
            ResolvedPass {
                kind: EnginePassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0, 2],
                output: usize::MAX,
            },
        ],
        params_bytes: Arc::from(params_bytes),
        cpu: Arc::new(SeparableBlurCpu),
        gpu,
        gpu_disabled: false,
    }
}

#[test]
fn gpu_vs_cpu_preview_whole_region_dual_plane_and_finish_parity() {
    let mut gpu = PreviewRenderer::with_gpu(&Options::default());
    if gpu.gpu().is_none() {
        eprintln!("Skipping GPU preview parity test: no hardware GPU adapter available");
        return;
    }
    let mut cpu = PreviewRenderer::default();
    let (im, mut r) = synthetic_profiled_photo(160, 120, 1.0);
    r.sharpening = 0.35;
    r.effects.vignette = -0.25;
    r.effects.grain = 0.20;

    let filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![gain_resolved_filter(
            "disp",
            ModelStage::Display,
            1.25,
            None,
            true,
            1,
        )],
        finish: vec![gain_resolved_filter(
            "fin",
            ModelStage::Finish,
            0.85,
            None,
            true,
            2,
        )],
        notices: Vec::new(),
        cache_key: [42; 32],
        gpu_disabler: None,
    });
    gpu.set_filters(filters.clone());
    cpu.set_filters(filters);

    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };

    // 1. Whole-photo Fit preview + dual-plane Melissa RGB histogram
    let gpu_out = gpu
        .render_to(&im, &r, 128, None, Cancel::NEVER, Some(&display))
        .expect("GPU whole preview");
    assert!(
        gpu.used_gpu(),
        "expected GPU preview with display+finish filters (fallback={:?})",
        gpu.fallback_reason()
    );
    let Output::Frame(gpu_frame) = gpu_out else {
        panic!("expected Output::Frame from GPU preview");
    };
    let (gw, gh, gpu_rgba) = gpu_frame.pixels.expect("Display::pixels requested");

    let cpu_out = cpu
        .render_to(&im, &r, 128, None, Cancel::NEVER, None)
        .expect("CPU whole preview");
    let Output::Pixels(cpu_rendered, cpu_judged) = cpu_out else {
        panic!("expected Output::Pixels from CPU preview");
    };
    assert_eq!((gw, gh), (cpu_rendered.width, cpu_rendered.height));
    let cpu_rgb8 = cpu_rendered.rgb8();
    let mut max_diff = 0i32;
    for i in 0..(gw * gh) as usize {
        for c in 0..3 {
            let d = (gpu_rgba[i * 4 + c] as i32 - cpu_rgb8[i * 3 + c] as i32).abs();
            max_diff = max_diff.max(d);
        }
    }
    assert!(
        max_diff <= 2,
        "GPU vs CPU whole preview max 8-bit diff = {max_diff}"
    );

    // Dual-plane Melissa RGB histogram parity (wide-gamut ProPhoto finish filter on judged plane)
    let cpu_hist = &cpu_judged.histogram;
    let total_gpu: u64 = gpu_frame.histogram.bins[0].iter().map(|&v| v as u64).sum();
    let total_cpu: u64 = cpu_hist.bins[0].iter().map(|&v| v as u64).sum();
    assert_eq!(total_gpu, total_cpu);
    assert!(total_gpu > 0);
    // Compare mean bin per channel to verify wide-gamut ProPhoto finish filter ran on judged plane!
    for ch in 0..3 {
        let mean_g: f64 = gpu_frame.histogram.bins[ch]
            .iter()
            .enumerate()
            .map(|(b, &c)| b as f64 * c as f64)
            .sum::<f64>()
            / total_gpu as f64;
        let mean_c: f64 = cpu_hist.bins[ch]
            .iter()
            .enumerate()
            .map(|(b, &c)| b as f64 * c as f64)
            .sum::<f64>()
            / total_cpu as f64;
        assert!(
            (mean_g - mean_c).abs() < 1.0,
            "channel {ch} Melissa RGB histogram mean diverged: gpu={mean_g:.2} cpu={mean_c:.2}"
        );
    }

    // 2. 100% region preview (verifies 4-byte fault readback on region frames + region parity)
    let region = [24, 16, 64, 48];
    let reg_display = Display {
        slot: Slot::Region,
        ..display
    };
    let gpu_reg = gpu
        .render_to(&im, &r, 0, Some(region), Cancel::NEVER, Some(&reg_display))
        .expect("GPU region preview");
    let Output::Frame(gpu_reg_frame) = gpu_reg else {
        panic!("expected GPU region Frame");
    };
    let (rw, rh, gpu_reg_rgba) = gpu_reg_frame.pixels.expect("region pixels");
    let cpu_reg = cpu
        .render_to(&im, &r, 0, Some(region), Cancel::NEVER, None)
        .expect("CPU region preview");
    let Output::Pixels(cpu_reg_rendered, _) = cpu_reg else {
        panic!("expected CPU region Pixels");
    };
    assert_eq!((rw, rh), (64, 48));
    let cpu_reg_rgb8 = cpu_reg_rendered.rgb8();
    let mut reg_max_diff = 0i32;
    for i in 0..(rw * rh) as usize {
        for c in 0..3 {
            let d = (gpu_reg_rgba[i * 4 + c] as i32 - cpu_reg_rgb8[i * 3 + c] as i32).abs();
            reg_max_diff = reg_max_diff.max(d);
        }
    }
    assert!(
        reg_max_diff <= 2,
        "GPU vs CPU 100% region preview max 8-bit diff = {reg_max_diff}"
    );
}

#[test]
fn gpu_vs_cpu_multipass_downsampled_masked_and_banded_export_parity() {
    let backend = ExportBackend::auto();
    let (im, mut r) = synthetic_profiled_photo(197, 131, 1.0);
    r.sharpening = 0.25;
    r.effects.vignette = -0.15;
    // Two masks: mask 0 (left half, Kernel blend separable div-2 blur), mask 1 (right half, Auto blend gain)
    r.masks.push(MaskGroup {
        components: vec![MaskComponent {
            op: MaskOp::Add,
            invert: false,
            invert_after: false,
            opacity: 1.0,
            shape: MaskShape::Linear {
                from: [0.45, 0.5],
                to: [0.55, 0.5],
            },
        }],
        ..Default::default()
    });
    r.masks.push(MaskGroup {
        components: vec![MaskComponent {
            op: MaskOp::Add,
            invert: false,
            invert_after: false,
            opacity: 1.0,
            shape: MaskShape::Linear {
                from: [0.55, 0.5],
                to: [0.45, 0.5],
            },
        }],
        ..Default::default()
    });
    let valid = r.checked().unwrap();

    let filters = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![separable_blur_resolved(
            ModelStage::Display,
            0.8,
            Some(0),
            11,
        )],
        finish: vec![gain_resolved_filter(
            "masked-fin",
            ModelStage::Finish,
            1.2,
            Some(1),
            true,
            12,
        )],
        notices: Vec::new(),
        cache_key: [11; 32],
        gpu_disabler: None,
    };

    let (gpu_img, gpu_notices) = backend
        .render_export_with_filters(
            &im,
            &valid,
            None,
            0,
            OutputSpace::AdobeRgb,
            ExportFormat::F32,
            &filters,
            Cancel::NEVER,
        )
        .expect("GPU export");
    let status = backend.status();
    if !status.gpu_active {
        eprintln!(
            "Skipping GPU export parity assertion: no hardware GPU adapter ({:?})",
            status.fallback_reason
        );
        return;
    }
    assert_eq!(status.gpu_renders, 1, "expected GPU export to execute");
    assert!(gpu_notices.is_empty());

    let (cpu_img, cpu_notices) = render_export_with_filters(
        &im,
        &valid,
        None,
        0,
        OutputSpace::AdobeRgb,
        &filters,
        Cancel::NEVER,
    )
    .expect("CPU export");
    assert!(cpu_notices.is_empty());

    let gpu_px = gpu_img.pixels();
    let cpu_px = cpu_img.pixels();
    assert_eq!(gpu_px.len(), cpu_px.len());
    let mut max_diff = 0.0f32;
    let mut max_at = (0usize, [0.0f32; 3], [0.0f32; 3]);
    for (idx, (g, c)) in gpu_px.iter().zip(cpu_px.iter()).enumerate() {
        for ch in 0..3 {
            let d = (g[ch] - c[ch]).abs();
            if d > max_diff {
                max_diff = d;
                max_at = (idx, *g, *c);
            }
        }
    }
    assert!(
        max_diff < 2e-3,
        "GPU vs CPU odd-size multi-pass masked AdobeRGB export max_diff={max_diff} at ({}, {}) gpu={:?} cpu={:?}",
        max_at.0 % 197,
        max_at.0 / 197,
        max_at.1,
        max_at.2,
    );
}

#[test]
fn gpu_vs_cpu_hdr_and_sdr_pair_export_parity() {
    let backend = ExportBackend::auto();
    let (im, mut r) = synthetic_profiled_photo(128, 96, 3.0);
    r.hdr.enabled = true;
    r.hdr.limit = 4.0;
    r.sharpening = 0.20;
    let valid = r.checked().unwrap();

    let filters = ResolvedFilters {
        is_hdr_edit: true,
        display: vec![gain_resolved_filter(
            "hdr-disp",
            ModelStage::Display,
            1.15,
            None,
            true,
            21,
        )],
        finish: vec![gain_resolved_filter(
            "hdr-fin",
            ModelStage::Finish,
            0.95,
            None,
            true,
            22,
        )],
        notices: Vec::new(),
        cache_key: [21; 32],
        gpu_disabler: None,
    };

    let (gpu_master, gpu_base, notices) = backend
        .render_hdr_and_sdr_with_filters(&im, &valid, None, 0, &filters, Cancel::NEVER)
        .expect("GPU HDR+SDR pair");
    let status = backend.status();
    if !status.gpu_active {
        eprintln!("Skipping GPU HDR+SDR parity test: no hardware GPU adapter");
        return;
    }
    assert_eq!(status.gpu_renders, 1);
    assert!(notices.is_empty());

    let (cpu_master, _) =
        render_hdr_with_filters(&im, &valid, None, 0, &filters, Cancel::NEVER).expect("CPU HDR");
    let (cpu_base, _) = render_export_with_filters(
        &im,
        &valid,
        None,
        0,
        OutputSpace::Srgb,
        &filters,
        Cancel::NEVER,
    )
    .expect("CPU SDR base");

    let mut hdr_max_diff = 0.0f32;
    let mut above_white = false;
    for (g, c) in gpu_master.pixels.iter().zip(&cpu_master.pixels) {
        for ch in 0..3 {
            if g[ch] > 1.2 {
                above_white = true;
            }
            hdr_max_diff = hdr_max_diff.max((g[ch] - c[ch]).abs());
        }
    }
    assert!(
        above_white,
        "HDR master must preserve values > 1.0 across GPU filters"
    );
    assert!(
        hdr_max_diff < 5e-3,
        "GPU vs CPU HDR master max_diff={hdr_max_diff}"
    );

    let g_sdr = gpu_base.pixels();
    let c_sdr = cpu_base.pixels();
    let mut sdr_max_diff = 0.0f32;
    for (g, c) in g_sdr.iter().zip(c_sdr.iter()) {
        for ch in 0..3 {
            sdr_max_diff = sdr_max_diff.max((g[ch] - c[ch]).abs());
        }
    }
    assert!(
        sdr_max_diff < 2e-3,
        "GPU vs CPU HDR gain-map SDR base max_diff={sdr_max_diff}"
    );
}

#[test]
fn gpu_fault_nan_and_nested_helper_loop_discard_frame_disable_digest_and_fallback_to_cpu() {
    let mut renderer = PreviewRenderer::with_gpu(&Options::default());
    if renderer.gpu().is_none() {
        eprintln!("Skipping GPU fault test: no hardware GPU adapter available");
        return;
    }
    let (im, r) = synthetic_profiled_photo(64, 48, 1.0);

    // Subtest A: WGSL emitting NaN on a 100% region frame (must catch via 4B fault readback,
    // discard GPU frame, disable digest, fall back cleanly to CPU, and KEEP GPU ALIVE!)
    let nan_manifest = gain_manifest("nan-gpu", FilterStage::Display, true);
    let nan_wgsl = r#"
fn apply(pos: vec2<u32>) -> vec4<f32> {
    let bad = sqrt(-abs(p.gain) - 1.0);
    return vec4<f32>(bad, bad, bad, 1.0);
}
"#;
    let nan_gpu = Arc::new(compile_filter_wgsl(&nan_manifest, nan_wgsl).expect("compile nan wgsl"));
    let disabled_flag = Arc::new(AtomicBool::new(false));
    let disabled_flag_cb = disabled_flag.clone();
    let nan_digest = [0xAAu8; 32];
    let mut params_bytes = vec![0u8; 16];
    params_bytes[0..4].copy_from_slice(&1.0f32.to_le_bytes());

    let nan_filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "nan-1".into(),
            extension_id: "dev.bad.gpu".into(),
            filter_id: "nan-gpu".into(),
            filter_name: "NaN Filter".into(),
            stage: ModelStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: true,
            content_digest: nan_digest,
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: EnginePassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from(params_bytes.clone()),
            cpu: Arc::new(GainCpu), // CPU reference succeeds cleanly!
            gpu: nan_gpu,
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0xAA; 32],
        gpu_disabler: Some(Arc::new(move |digest, _reason| {
            if digest == nan_digest {
                disabled_flag_cb.store(true, Ordering::SeqCst);
            }
        })),
    });
    renderer.set_filters(nan_filters);
    let region_display = Display {
        slot: Slot::Region,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    let out = renderer
        .render_to(
            &im,
            &r,
            0,
            Some([8, 8, 32, 24]),
            Cancel::NEVER,
            Some(&region_display),
        )
        .expect("faulted GPU region must fall back cleanly to CPU");
    assert!(
        disabled_flag.load(Ordering::SeqCst),
        "NaN on GPU region frame must invoke gpu_disabler for the faulting digest"
    );
    // Must have fallen back to CPU Pixels (faulted GPU frame discarded, never returned!)
    let Output::Pixels(cpu_fallback, _) = out else {
        panic!("faulted GPU frame must be discarded and replaced by CPU fallback");
    };
    assert_eq!((cpu_fallback.width, cpu_fallback.height), (32, 24));
    assert!(
        cpu_fallback
            .pixels
            .iter()
            .all(|p| p.iter().all(|v| v.is_finite()))
    );
    // GPU itself must remain healthy and active for filterless renders!
    assert!(
        renderer.gpu().is_some(),
        "GPU filter fault must NOT disable the preview GPU device"
    );

    // Subtest B: Nested helper-function loop exceeding RM_MAX_ITERS on ExportBackend
    let loop_manifest = gain_manifest("nested-loop", FilterStage::Display, true);
    let loop_wgsl = r#"
fn spin_inner(n: u32) -> f32 {
    var acc = 0.0;
    for (var j = 0u; j < n; j++) {
        acc += 0.0001;
    }
    return acc;
}
fn apply(pos: vec2<u32>) -> vec4<f32> {
    var s = 0.0;
    for (var i = 0u; i < 100u; i++) {
        s += spin_inner(100u);
    }
    return sample_in0(0, 0) + vec4<f32>(s, 0.0, 0.0, 0.0);
}
"#;
    let loop_gpu =
        Arc::new(compile_filter_wgsl(&loop_manifest, loop_wgsl).expect("compile nested loop wgsl"));
    let loop_disabled = Arc::new(AtomicBool::new(false));
    let loop_disabled_cb = loop_disabled.clone();
    let loop_digest = [0xBBu8; 32];
    let loop_filters = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "loop-1".into(),
            extension_id: "dev.bad.gpu".into(),
            filter_id: "nested-loop".into(),
            filter_name: "Nested Loop".into(),
            stage: ModelStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: true,
            content_digest: loop_digest,
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: EnginePassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from(params_bytes),
            cpu: Arc::new(GainCpu),
            gpu: loop_gpu,
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0xBB; 32],
        gpu_disabler: Some(Arc::new(move |digest, _reason| {
            if digest == loop_digest {
                loop_disabled_cb.store(true, Ordering::SeqCst);
            }
        })),
    };
    let backend = ExportBackend::auto();
    let valid = r.checked().unwrap();
    let (exported, _notices) = backend
        .render_export_with_filters(
            &im,
            &valid,
            None,
            0,
            OutputSpace::Srgb,
            ExportFormat::F32,
            &loop_filters,
            Cancel::NEVER,
        )
        .expect("loop-budget GPU export fault must fall back cleanly to CPU");
    assert!(
        loop_disabled.load(Ordering::SeqCst),
        "nested helper loop exceeding RM_MAX_ITERS must trip FAULT_BUDGET_BIT and disable GPU digest"
    );
    assert_eq!(backend.status().cpu_renders, 1);
    assert!(
        backend.status().gpu_active,
        "GPU export device must remain active after a per-photo filter fault"
    );
    let px = exported.pixels();
    assert!(px.iter().all(|p| p.iter().all(|v| v.is_finite())));
}

#[test]
fn gpu_mask_auto_blend_dual_plane_finish_and_multiframe_has_no_buffer_aliasing() {
    let mut gpu = PreviewRenderer::with_gpu(&Options::default());
    if gpu.gpu().is_none() {
        return;
    }
    let mut cpu = PreviewRenderer::default();
    let (im, mut r) = synthetic_profiled_photo(128, 96, 1.0);
    r.masks.push(MaskGroup {
        components: vec![MaskComponent {
            op: MaskOp::Add,
            invert: false,
            invert_after: false,
            opacity: 1.0,
            shape: MaskShape::Linear {
                from: [0.3, 0.5],
                to: [0.7, 0.5],
            },
        }],
        ..Default::default()
    });
    // Masked Finish filter with `MaskBlend::Auto` rendered with dual-plane judging
    // (`display != None`, histogram enabled) across multiple frames exercises
    // `record_stage` repeatedly (sRGB plane + ProPhoto judged plane + 2nd frame)
    // and would immediately trip wgpu buffer-aliasing validation without the ping/pong fix.
    let filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![gain_resolved_filter(
            "masked-disp-auto",
            ModelStage::Display,
            1.15,
            Some(0),
            true,
            1,
        )],
        finish: vec![gain_resolved_filter(
            "masked-fin-auto",
            ModelStage::Finish,
            1.25,
            Some(0),
            true,
            2,
        )],
        notices: Vec::new(),
        cache_key: [0x5A; 32],
        gpu_disabler: None,
    });
    gpu.set_filters(filters.clone());
    cpu.set_filters(filters);

    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    for frame_idx in 0..2 {
        let gpu_out = gpu
            .render_to(&im, &r, 0, None, Cancel::NEVER, Some(&display))
            .expect("GPU MaskBlend::Auto dual-plane render");
        assert!(
            gpu.fallback_reason().is_none(),
            "GPU must remain active on frame {frame_idx}: {:?}",
            gpu.fallback_reason()
        );
        let Output::Frame(gpu_frame) = gpu_out else {
            panic!("expected GPU Frame on frame {frame_idx}, got CPU fallback");
        };
        let (gw, gh, gpu_rgba) = gpu_frame.pixels.expect("frame pixels");
        let cpu_out = cpu
            .render_to(&im, &r, 0, None, Cancel::NEVER, None)
            .expect("CPU reference");
        let Output::Pixels(cpu_rendered, _) = cpu_out else {
            panic!("expected CPU Pixels");
        };
        let cpu_rgb8 = cpu_rendered.rgb8();
        let mut max_diff = 0i32;
        for i in 0..(gw * gh) as usize {
            for c in 0..3 {
                let d = (gpu_rgba[i * 4 + c] as i32 - cpu_rgb8[i * 3 + c] as i32).abs();
                max_diff = max_diff.max(d);
            }
        }
        assert!(
            max_diff <= 2,
            "frame {frame_idx}: MaskBlend::Auto dual-plane GPU vs CPU max 8-bit diff = {max_diff}"
        );
    }
}

/// Verifies `scale-div = 16` separable GPU downsampling (`downsample_rgba_h`/`v` and
/// `extract_mask_h`/`downsample_mask_v`) matches CPU box downsampling on odd dimensions.
#[test]
fn gpu_scale_div_16_separable_downsample_matches_cpu() {
    let Ok(proc) = rawmakase_engine::develop::gpu::Processor::new(&Options::default()) else {
        return;
    };
    struct Div16Cpu;
    impl CpuFilterKernel for Div16Cpu {
        fn apply_tiled(
            &self,
            args: CpuApplyArgs<'_>,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, FilterFault> {
            let (eff_div, active_reach) = eff_div_and_reach(16, 4, args.render_scale);
            let (ds_src, dw, dh) = if eff_div > 1 {
                downsample_rgba(args.src, args.width, args.height, eff_div as usize)
            } else {
                (args.src.to_vec(), args.width, args.height)
            };
            let ds_mask = args.mask.map(|m| {
                if eff_div > 1 {
                    downsample_mask(m, args.width, args.height, eff_div as usize).0
                } else {
                    m.to_vec()
                }
            });
            let r = active_reach as isize;
            let mut h_buf = vec![0.0f32; dw * dh * 4];
            for y in 0..dh {
                for x in 0..dw {
                    let mut acc = [0.0f32; 3];
                    let mut wsum = 0.0f32;
                    for dx in -r..=r {
                        let sx = (x as isize + dx).clamp(0, dw as isize - 1) as usize;
                        let idx = y * dw + sx;
                        let w = ds_mask.as_ref().map_or(1.0, |m| m[idx]);
                        for c in 0..3 {
                            acc[c] += ds_src[idx * 4 + c] * w;
                        }
                        wsum += w;
                    }
                    let o = (y * dw + x) * 4;
                    if wsum > 1e-5 {
                        for c in 0..3 {
                            h_buf[o + c] = acc[c] / wsum;
                        }
                    } else {
                        h_buf[o..(o + 3)].copy_from_slice(&ds_src[o..(o + 3)]);
                    }
                    h_buf[o + 3] = 1.0;
                }
            }
            let up = if eff_div > 1 {
                upsample_rgba(&h_buf, dw, dh, args.width, args.height, eff_div as usize)
            } else {
                h_buf
            };
            let mut out = vec![0.0f32; args.width * args.height * 4];
            for i in 0..(args.width * args.height) {
                let m = args.mask.map_or(1.0, |ms| ms[i]);
                let t = (m * args.mask_amount * 0.5).clamp(0.0, 1.0);
                for c in 0..3 {
                    out[i * 4 + c] = args.src[i * 4 + c] * (1.0 - t) + up[i * 4 + c] * t;
                }
                out[i * 4 + 3] = 1.0;
            }
            Ok(out)
        }
    }

    let spec = Filter {
        id: "div16-blur".into(),
        name: "Div16 Blur".into(),
        description: None,
        stage: FilterStage::Display,
        scope: FilterScope::Mask,
        mask_blend: Some(ProtoMaskBlend::Kernel),
        hdr: false,
        params_version: 1,
        kind: None,
        reach: None,
        entry: None,
        gpu: "div16.wgsl".into(),
        cpu: "div16.wasm".into(),
        buffers: vec!["h".into()],
        passes: vec![
            FilterPass {
                entry: "blur_h".into(),
                kind: FilterPassKind::Horizontal,
                reach: 4,
                scale_div: 16,
                inputs: vec!["src".into()],
                output: "h".into(),
            },
            FilterPass {
                entry: "composite".into(),
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec!["src".into(), "h".into()],
                output: "dst".into(),
            },
        ],
        params: vec![],
    };
    let wgsl = r#"
fn blur_h(xy: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_x);
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dx = -r; dx <= r; dx++) {
        let w = sample_mask(dx, 0);
        acc += sample_in0(dx, 0).rgb * w;
        wsum += w;
    }
    if wsum > 1e-5 {
        return vec4<f32>(acc / wsum, 1.0);
    }
    return vec4<f32>(sample_in0(0, 0).rgb, 1.0);
}
fn composite(xy: vec2<u32>) -> vec4<f32> {
    let s = sample_in0(0, 0).rgb;
    let b = sample_in1(0, 0).rgb;
    let m = sample_mask(0, 0);
    let t = clamp(m * ctx.mask_amount * 0.5, 0.0, 1.0);
    return vec4<f32>(mix(s, b, t), 1.0);
}
"#;
    let gpu_program = compile_filter_wgsl(&spec, wgsl).expect("div16 WGSL compiles");
    let resolved_filter = ResolvedFilter {
        instance_id: "div16-inst".into(),
        extension_id: "dev.test.div16".into(),
        filter_id: "div16-blur".into(),
        filter_name: "Div16 Blur".into(),
        stage: ModelStage::Display,
        mask_group: Some(0),
        mask_amount: 1.0,
        mask_blend: MaskBlend::Kernel,
        seed: 1,
        hdr: false,
        content_digest: [0x16; 32],
        params_bytes: Arc::from([0u8; 4].as_slice()),
        num_buffers: 1,
        passes: vec![
            ResolvedPass {
                kind: EnginePassKind::Horizontal,
                reach: 4,
                scale_div: 16,
                inputs: vec![0],
                output: 1,
            },
            ResolvedPass {
                kind: EnginePassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0, 1],
                output: usize::MAX,
            },
        ],
        cpu: Arc::new(Div16Cpu),
        gpu: Arc::new(gpu_program),
        gpu_disabled: false,
    };

    let (im, mut r) = synthetic_profiled_photo(197, 131, 1.0);
    r.masks.push(MaskGroup {
        name: "Radial".into(),
        components: vec![MaskComponent {
            shape: MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.4, 0.4],
                angle: 0.0,
                feather: 0.4,
            },
            op: MaskOp::Add,
            invert: false,
            opacity: 1.0,
            invert_after: false,
        }],
        amount: 1.0,
        ..Default::default()
    });
    let filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![resolved_filter],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0x16; 32],
        gpu_disabler: None,
    });
    let mut gpu = PreviewRenderer::with_processor(Ok(proc));
    let mut cpu = PreviewRenderer::default();
    gpu.set_filters(filters.clone());
    cpu.set_filters(filters);

    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    let Output::Frame(frame) = gpu
        .render_to(&im, &r, 0, None, Cancel::NEVER, Some(&display))
        .expect("GPU div16 render")
    else {
        panic!("expected GPU Frame for scale-div=16 filter");
    };
    let (gw, gh, gpu_rgba) = frame.pixels.expect("gpu pixels");
    let Output::Pixels(cpu_rendered, _) = cpu
        .render_to(&im, &r, 0, None, Cancel::NEVER, None)
        .expect("CPU div16 render")
    else {
        panic!("expected CPU Pixels");
    };
    let cpu_rgb8 = cpu_rendered.rgb8();
    let mut max_diff = 0i32;
    for i in 0..(gw * gh) as usize {
        for c in 0..3 {
            let d = (gpu_rgba[i * 4 + c] as i32 - cpu_rgb8[i * 3 + c] as i32).abs();
            max_diff = max_diff.max(d);
        }
    }
    assert!(
        max_diff <= 2,
        "scale-div=16 separable downsample GPU vs CPU max 8-bit diff = {max_diff}"
    );
}

/// Verifies a rendered SDR file (`Source::Rendered` + `Recipe::for_rendered`) with a
/// masked extension filter executes on the GPU (`Output::Frame`) and matches CPU.
#[test]
fn gpu_rendered_sdr_jpeg_with_masked_filter_runs_on_gpu_and_matches_cpu() {
    let Ok(proc) = rawmakase_engine::develop::gpu::Processor::new(&Options::default()) else {
        return;
    };
    let (mut im, _) = synthetic_profiled_photo(131, 97, 1.0);
    im.metadata.source = rawmakase_model::camera_data::Source::Rendered;
    im.metadata.cam_xyz = [[0.0; 3]; 3];
    let mut r = Recipe::for_rendered(&im.metadata);
    r.masks.push(MaskGroup {
        name: "Skin".into(),
        components: vec![MaskComponent {
            shape: MaskShape::Radial {
                center: [0.5, 0.5],
                radii: [0.35, 0.35],
                angle: 0.0,
                feather: 0.5,
            },
            op: MaskOp::Add,
            invert: false,
            opacity: 1.0,
            invert_after: false,
        }],
        amount: 1.0,
        ..Default::default()
    });
    let filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![gain_resolved_filter(
            "rendered-masked",
            ModelStage::Display,
            1.2,
            Some(0),
            true,
            0x71,
        )],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0x71; 32],
        gpu_disabler: None,
    });
    let mut gpu = PreviewRenderer::with_processor(Ok(proc));
    let mut cpu = PreviewRenderer::default();
    gpu.set_filters(filters.clone());
    cpu.set_filters(filters);

    let display = Display {
        slot: Slot::Whole,
        clipping: ClipOverlay::NONE,
        monitor: None,
        navigator: None,
        thumbnail: None,
        scope: None,
        samples: false,
        pixels: true,
    };
    let Output::Frame(frame) = gpu
        .render_to(&im, &r, 0, None, Cancel::NEVER, Some(&display))
        .expect("GPU rendered SDR render")
    else {
        panic!("expected GPU Frame for rendered SDR JPEG with masked filter");
    };
    let (gw, gh, gpu_rgba) = frame.pixels.expect("gpu pixels");
    let Output::Pixels(cpu_rendered, _) = cpu
        .render_to(&im, &r, 0, None, Cancel::NEVER, None)
        .expect("CPU rendered SDR render")
    else {
        panic!("expected CPU Pixels");
    };
    let cpu_rgb8 = cpu_rendered.rgb8();
    let mut max_diff = 0i32;
    for i in 0..(gw * gh) as usize {
        for c in 0..3 {
            let d = (gpu_rgba[i * 4 + c] as i32 - cpu_rgb8[i * 3 + c] as i32).abs();
            max_diff = max_diff.max(d);
        }
    }
    assert!(
        max_diff <= 2,
        "rendered SDR JPEG GPU vs CPU max 8-bit diff = {max_diff}"
    );
}
