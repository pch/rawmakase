//! Phase 2 engine integration tests for extension filters, unified halos,
//! masked filters, cache hits, colorimetric parity, HDR, and runtime fault isolation.
use super::filters::{
    CpuApplyArgs, CpuFilterKernel, FilterFault, FilterNoticeKind, FilterPassKind, GpuFilterProgram,
    MaskBlend, ResolvedFilter, ResolvedFilters, ResolvedPass,
};
use super::{
    PreviewRenderer, render_export_with_filters, render_hdr_with_filters, render_with_filters,
};
use crate::camera_data::{CameraImage, Metadata};
use crate::camera_profiles::CameraProfile;
use crate::color::OutputSpace;
use crate::model::filters::{FilterInstance, FilterStage};
use crate::model::masks::{LocalAdjust, MaskComponent, MaskGroup, MaskShape};
use crate::model::recipe::Recipe;
use rawmakase_cancel::Cancel;
use std::collections::BTreeMap;
use std::sync::Arc;

fn synthetic_photo(w: u32, h: u32) -> CameraImage {
    let metadata = Metadata {
        width: w,
        height: h,
        wb: [1.; 3],
        daylight_wb: [1.; 3],
        cam_xyz: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        matrix: [[1., 0., 0.], [0., 1., 0.], [0., 0., 1.]],
        ..Default::default()
    };
    let mut pixels = Vec::with_capacity((w * h) as usize);
    for y in 0..h {
        for x in 0..w {
            // High-contrast step edge + gradient so halo and bleed errors show up immediately.
            let step = if x < w / 2 { 0.08 } else { 0.72 };
            let grad = (y as f32 / h as f32) * 0.25;
            let stripe = if (x + y) % 7 < 3 { 0.12 } else { 0.0 };
            pixels.push([
                step + grad * 0.8 + stripe,
                step * 0.7 + grad * 0.4,
                0.15 + grad * 0.9,
            ]);
        }
    }
    CameraImage {
        recovered: Default::default(),
        width: w,
        height: h,
        pixels: pixels.into(),
        metadata,
        fast: false,
        scale_factor: 1.,
        scale_clipped: 0,
        hdr: Default::default(),
        infrared: Default::default(),
    }
}

fn empty_gpu() -> Arc<GpuFilterProgram> {
    Arc::new(GpuFilterProgram {
        passes_f32_mask: Vec::new(),
        passes_u8_mask: Vec::new(),
    })
}

/// Pure-Rust separable box-blur + optional `scale-div` mock kernel implementing the exact
/// Phase 2 resampling contract (in-bounds partial edge box average + pixel-center bilinear upsample).
struct SeparableBlurKernel {
    gain: f32,
    mask_normalized: bool,
}

fn downsample_rgba_ref(src: &[f32], w: usize, h: usize, k: usize) -> (Vec<f32>, usize, usize) {
    if k <= 1 {
        return (src.to_vec(), w, h);
    }
    let cw = w.div_ceil(k);
    let ch = h.div_ceil(k);
    let mut dst = vec![0.0f32; cw * ch * 4];
    for gy in 0..ch {
        let y0 = gy * k;
        let y1 = (y0 + k).min(h);
        for gx in 0..cw {
            let x0 = gx * k;
            let x1 = (x0 + k).min(w);
            let mut sum = [0.0f32; 4];
            let count = ((x1 - x0) * (y1 - y0)) as f32;
            for y in y0..y1 {
                for x in x0..x1 {
                    let i = (y * w + x) * 4;
                    for c in 0..4 {
                        sum[c] += src[i + c];
                    }
                }
            }
            let o = (gy * cw + gx) * 4;
            for c in 0..4 {
                dst[o + c] = sum[c] / count;
            }
        }
    }
    (dst, cw, ch)
}

fn upsample_rgba_ref(
    src: &[f32],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    k: usize,
) -> Vec<f32> {
    if k <= 1 && sw == dw && sh == dh {
        return src.to_vec();
    }
    let mut dst = vec![0.0f32; dw * dh * 4];
    let kf = k as f32;
    for y in 0..dh {
        let fy = (y as f32 + 0.5) / kf - 0.5;
        let y0 = fy.floor() as isize;
        let ty = fy - y0 as f32;
        let cy0 = y0.clamp(0, sh as isize - 1) as usize;
        let cy1 = (y0 + 1).clamp(0, sh as isize - 1) as usize;
        for x in 0..dw {
            let fx = (x as f32 + 0.5) / kf - 0.5;
            let x0 = fx.floor() as isize;
            let tx = fx - x0 as f32;
            let cx0 = x0.clamp(0, sw as isize - 1) as usize;
            let cx1 = (x0 + 1).clamp(0, sw as isize - 1) as usize;
            let o = (y * dw + x) * 4;
            for c in 0..4 {
                let p00 = src[(cy0 * sw + cx0) * 4 + c];
                let p10 = src[(cy0 * sw + cx1) * 4 + c];
                let p01 = src[(cy1 * sw + cx0) * 4 + c];
                let p11 = src[(cy1 * sw + cx1) * 4 + c];
                dst[o + c] =
                    (p00 * (1. - tx) + p10 * tx) * (1. - ty) + (p01 * (1. - tx) + p11 * tx) * ty;
            }
        }
    }
    dst
}

impl CpuFilterKernel for SeparableBlurKernel {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        let (w, h) = (args.width, args.height);
        let scale_div = args
            .passes
            .iter()
            .map(|p| super::filters::eff_div_and_reach(p.scale_div, p.reach, args.render_scale).0)
            .max()
            .unwrap_or(1) as usize;
        let reach = args
            .passes
            .iter()
            .map(|p| super::filters::eff_div_and_reach(p.scale_div, p.reach, args.render_scale).1)
            .max()
            .unwrap_or(0) as isize;

        let (small, cw, ch) = downsample_rgba_ref(args.src, w, h, scale_div);
        // Horizontal blur (clamped to buffer edge)
        let mut hblur = vec![0.0f32; cw * ch * 4];
        for y in 0..ch {
            for x in 0..cw {
                let mut sum = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for dx in -reach..=reach {
                    let sx = (x as isize + dx).clamp(0, cw as isize - 1) as usize;
                    let mw = if self.mask_normalized && scale_div == 1 {
                        args.mask.map_or(1.0, |m| m[y * cw + sx])
                    } else {
                        1.0
                    };
                    let idx = (y * cw + sx) * 4;
                    for c in 0..3 {
                        sum[c] += small[idx + c] * mw;
                    }
                    wsum += mw;
                }
                let o = (y * cw + x) * 4;
                let src_i = o;
                for c in 0..3 {
                    hblur[o + c] = if wsum > 1e-6 {
                        sum[c] / wsum
                    } else {
                        small[src_i + c]
                    };
                }
                hblur[o + 3] = 1.0;
            }
        }
        // Vertical blur
        let mut vblur = vec![0.0f32; cw * ch * 4];
        for y in 0..ch {
            for x in 0..cw {
                let mut sum = [0.0f32; 3];
                let mut wsum = 0.0f32;
                for dy in -reach..=reach {
                    let sy = (y as isize + dy).clamp(0, ch as isize - 1) as usize;
                    let mw = if self.mask_normalized && scale_div == 1 {
                        args.mask.map_or(1.0, |m| m[sy * cw + x])
                    } else {
                        1.0
                    };
                    let idx = (sy * cw + x) * 4;
                    for c in 0..3 {
                        sum[c] += hblur[idx + c] * mw;
                    }
                    wsum += mw;
                }
                let o = (y * cw + x) * 4;
                for c in 0..3 {
                    vblur[o + c] = if wsum > 1e-6 {
                        sum[c] / wsum
                    } else {
                        hblur[o + c]
                    };
                }
                vblur[o + 3] = 1.0;
            }
        }
        let mut up = upsample_rgba_ref(&vblur, cw, ch, w, h, scale_div);
        for i in 0..w * h {
            let m = args.mask.map_or(1.0, |ms| ms[i]);
            let blend = match args.mask_blend {
                MaskBlend::Auto => (m * args.mask_amount.min(1.0)).clamp(0.0, 1.0),
                MaskBlend::Kernel => (m * args.mask_amount).clamp(0.0, 1.0),
            };
            for c in 0..3 {
                let s = args.src[4 * i + c];
                let d = up[4 * i + c] * self.gain;
                up[4 * i + c] = s + (d - s) * blend;
            }
            up[4 * i + 3] = 1.0;
        }
        Ok(up)
    }
}

struct PointGainKernel {
    gain: [f32; 3],
}

impl CpuFilterKernel for PointGainKernel {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        let mut out = args.src.to_vec();
        for i in 0..args.width * args.height {
            let m = args.mask.map_or(1.0, |ms| ms[i]);
            let blend = (m * args.mask_amount.min(1.0)).clamp(0.0, 1.0);
            for c in 0..3 {
                let s = args.src[4 * i + c];
                out[4 * i + c] = s + (s * self.gain[c] - s) * blend;
            }
            out[4 * i + 3] = 1.0;
        }
        Ok(out)
    }
}

struct DesaturateKernel {
    amount: f32,
}

impl CpuFilterKernel for DesaturateKernel {
    fn apply_tiled(
        &self,
        args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        let mut out = args.src.to_vec();
        for i in 0..args.width * args.height {
            let r = args.src[4 * i];
            let g = args.src[4 * i + 1];
            let b = args.src[4 * i + 2];
            let y = 0.2627 * r + 0.6780 * g + 0.0593 * b;
            let k = self.amount;
            // Scale by 0.5 and mix toward Rec. 2020 luminance so even super-saturated
            // out-of-sRGB input lands cleanly inside sRGB gamut after the filter.
            out[4 * i] = 0.5 * (r + (y - r) * k);
            out[4 * i + 1] = 0.5 * (g + (y - g) * k);
            out[4 * i + 2] = 0.5 * (b + (y - b) * k);
            out[4 * i + 3] = 1.0;
        }
        Ok(out)
    }
}

struct FaultingKernel;
impl CpuFilterKernel for FaultingKernel {
    fn apply_tiled(
        &self,
        _args: CpuApplyArgs<'_>,
        _cancel: Cancel<'_>,
    ) -> Result<Vec<f32>, FilterFault> {
        Err(FilterFault::TrapOrFuel("simulated trap".into()))
    }
}

fn make_blur_filter(
    stage: FilterStage,
    scale_div: u32,
    reach: u32,
    mask_group: Option<usize>,
    mask_blend: MaskBlend,
    mask_normalized: bool,
) -> ResolvedFilter {
    ResolvedFilter {
        instance_id: format!("blur-{scale_div}-{reach}"),
        extension_id: "dev.test.blur".into(),
        filter_id: "blur".into(),
        filter_name: "Test Blur".into(),
        stage,
        mask_group,
        mask_amount: 1.0,
        mask_blend,
        seed: 1,
        hdr: true,
        content_digest: [1; 32],
        num_buffers: 2,
        passes: vec![
            ResolvedPass {
                kind: FilterPassKind::Horizontal,
                reach,
                scale_div,
                inputs: vec![0],
                output: 1,
            },
            ResolvedPass {
                kind: FilterPassKind::Vertical,
                reach,
                scale_div,
                inputs: vec![1],
                output: usize::MAX,
            },
        ],
        params_bytes: Arc::from([]),
        cpu: Arc::new(SeparableBlurKernel {
            gain: 1.0,
            mask_normalized,
        }),
        gpu: empty_gpu(),
        gpu_disabled: false,
    }
}

fn make_point_filter(
    stage: FilterStage,
    gain: [f32; 3],
    mask_group: Option<usize>,
    hdr: bool,
) -> ResolvedFilter {
    ResolvedFilter {
        instance_id: "gain-1".into(),
        extension_id: "dev.test.gain".into(),
        filter_id: "gain".into(),
        filter_name: "Test Gain".into(),
        stage,
        mask_group,
        mask_amount: 1.0,
        mask_blend: MaskBlend::Auto,
        seed: 2,
        hdr,
        content_digest: [2; 32],
        num_buffers: 0,
        passes: vec![ResolvedPass {
            kind: FilterPassKind::Point,
            reach: 0,
            scale_div: 1,
            inputs: vec![0],
            output: usize::MAX,
        }],
        params_bytes: Arc::from([]),
        cpu: Arc::new(PointGainKernel { gain }),
        gpu: empty_gpu(),
        gpu_disabled: false,
    }
}

#[test]
fn sdr_region_matches_full_under_mask_noise_and_sharpness_with_zero_global_sharpening() {
    let im = synthetic_photo(96, 80);
    for (name, adjust) in [
        (
            "mask_noise_only",
            LocalAdjust {
                noise: 0.9,
                ..Default::default()
            },
        ),
        (
            "mask_sharpness_only",
            LocalAdjust {
                sharpness: 0.9,
                ..Default::default()
            },
        ),
    ] {
        let mut r = Recipe {
            sharpening: 0.0,
            ..Default::default()
        };
        r.masks.push(MaskGroup {
            components: vec![MaskComponent::new(MaskShape::Linear {
                from: [0.0, 0.5],
                to: [0.01, 0.5],
            })],
            adjust,
            ..Default::default()
        });
        let valid = r.checked().unwrap();
        let empty = ResolvedFilters::none();
        let (full, _) =
            render_with_filters(&im, &valid, None, 0, None, &empty, Cancel::NEVER).unwrap();
        let region = [46, 20, 16, 24];
        let (tile, _) =
            render_with_filters(&im, &valid, None, 0, Some(region), &empty, Cancel::NEVER).unwrap();
        let mut max_diff = 0.0f32;
        for y in 0..region[3] {
            for x in 0..region[2] {
                let a = tile.pixels[(y * region[2] + x) as usize];
                let b = full.pixels[((region[1] + y) * full.width + region[0] + x) as usize];
                for c in 0..3 {
                    max_diff = max_diff.max((a[c] - b[c]).abs());
                }
            }
        }
        assert!(
            max_diff < 1e-5,
            "{name}: SDR region edge differed from full render by {max_diff}"
        );
    }
}

#[test]
fn odd_size_chained_display_sharpen_noise_and_scale_div_8_finish_matches_full_render() {
    let im = synthetic_photo(197, 131);
    let mut r = Recipe {
        sharpening: 0.6,
        ..Default::default()
    };
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.0, 0.5],
            to: [0.01, 0.5],
        })],
        adjust: LocalAdjust {
            noise: 0.5,
            ..Default::default()
        },
        ..Default::default()
    });
    let filters = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![make_blur_filter(
            FilterStage::Display,
            4,
            3,
            None,
            MaskBlend::Auto,
            false,
        )],
        finish: vec![make_blur_filter(
            FilterStage::Finish,
            8,
            2,
            None,
            MaskBlend::Auto,
            false,
        )],
        notices: Vec::new(),
        cache_key: [3; 32],
        gpu_disabler: None,
    };
    let valid = r.checked().unwrap();
    let (full, _) =
        render_with_filters(&im, &valid, None, 0, None, &filters, Cancel::NEVER).unwrap();
    // Odd region right across the central step edge AND touching the odd right/bottom edge.
    for region in [[83, 41, 35, 29], [160, 100, 37, 31], [0, 0, 29, 23]] {
        let (tile, _) =
            render_with_filters(&im, &valid, None, 0, Some(region), &filters, Cancel::NEVER)
                .unwrap();
        let mut max_diff = 0.0f32;
        for y in 0..region[3] {
            for x in 0..region[2] {
                let a = tile.pixels[(y * region[2] + x) as usize];
                let b = full.pixels[((region[1] + y) * full.width + region[0] + x) as usize];
                for c in 0..3 {
                    max_diff = max_diff.max((a[c] - b[c]).abs());
                }
            }
        }
        assert!(
            max_diff < 1e-5,
            "odd-dim region {region:?} differed from full render by {max_diff}"
        );
    }
}

#[test]
fn missing_filter_mask_before_adjusted_mask_and_hide_delete_cache_hit_stay_aligned() {
    let im = synthetic_photo(64, 48);
    let left_mask = MaskComponent::new(MaskShape::Linear {
        from: [0.49, 0.5],
        to: [0.51, 0.5],
    });
    let right_mask = MaskComponent::new(MaskShape::Linear {
        from: [0.51, 0.5],
        to: [0.49, 0.5],
    });

    // (a) Mask 0 is filter-only whose extension is missing (not in ResolvedFilters),
    // placed before Mask 1 (Exposure +1). Must render bit-identically to having only Mask 1!
    let mut with_missing = Recipe::default();
    with_missing.masks.push(MaskGroup {
        components: vec![left_mask.clone()],
        filters: vec![FilterInstance {
            instance_id: "missing-1".into(),
            extension_id: "dev.missing.ext".into(),
            filter_id: "smooth".into(),
            enabled: true,
            stage: FilterStage::Display,
            params_version: 1,
            seed: 1,
            params: BTreeMap::new(),
        }],
        ..Default::default()
    });
    with_missing.masks.push(MaskGroup {
        components: vec![right_mask.clone()],
        adjust: LocalAdjust {
            exposure: 1.0,
            ..Default::default()
        },
        ..Default::default()
    });

    let mut only_adjusted = Recipe::default();
    only_adjusted.masks.push(with_missing.masks[1].clone());

    let empty = ResolvedFilters::none();
    let (a, _) = render_with_filters(
        &im,
        &with_missing.checked().unwrap(),
        None,
        0,
        None,
        &empty,
        Cancel::NEVER,
    )
    .unwrap();
    let (b, _) = render_with_filters(
        &im,
        &only_adjusted.checked().unwrap(),
        None,
        0,
        None,
        &empty,
        Cancel::NEVER,
    )
    .unwrap();
    assert_eq!(
        a.pixels, b.pixels,
        "missing-filter mask must not shift later masks' indices"
    );

    // (b) Mask C before filter-only mask F; warm PreviewRenderer StageCache; hide C -> delete C -> render again.
    let mut r = Recipe::default();
    r.masks.push(MaskGroup {
        components: vec![left_mask],
        adjust: LocalAdjust {
            exposure: 0.5,
            ..Default::default()
        },
        ..Default::default()
    });
    r.masks.push(MaskGroup {
        components: vec![right_mask],
        ..Default::default()
    });

    let mut renderer = PreviewRenderer::default();
    // Warm cache with mask C visible and mask F at index 1
    let filters_idx1 = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![make_point_filter(
            FilterStage::Display,
            [1.4, 0.8, 0.8],
            Some(1),
            true,
        )],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [10; 32],
        gpu_disabler: None,
    });
    renderer.set_filters(filters_idx1);
    let _warm = renderer.render(&im, &r, 0, None, Cancel::NEVER).unwrap();

    // Hide mask C (now only mask F is active, at group_index = 1)
    r.masks[0].hidden = true;
    let after_hide = renderer.render(&im, &r, 0, None, Cancel::NEVER).unwrap();

    // Delete mask C: now mask F shifts to group_index = 0, while MaskKey.masks is identical!
    r.masks.remove(0);
    let filters_idx0 = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![make_point_filter(
            FilterStage::Display,
            [1.4, 0.8, 0.8],
            Some(0),
            true,
        )],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [11; 32],
        gpu_disabler: None,
    });
    renderer.set_filters(filters_idx0);
    let after_delete = renderer.render(&im, &r, 0, None, Cancel::NEVER).unwrap();
    assert_eq!(
        after_hide.pixels, after_delete.pixels,
        "MaskWeights::with_deltas must rebuild group_indices cleanly across cache hit after hide->delete"
    );
}

#[test]
fn kernel_mask_blend_prevents_cross_boundary_bleed() {
    // Left half black (0.0), right half bright white (0.8), masked on right half only.
    let mut im = synthetic_photo(64, 32);
    let mut pixels = Vec::with_capacity(64 * 32);
    for _y in 0..32 {
        for x in 0..64 {
            pixels.push(if x < 32 { [0.0; 3] } else { [0.8; 3] });
        }
    }
    im.pixels = pixels.into();

    let mut r = Recipe {
        sharpening: 0.0,
        ..Default::default()
    };
    // Sharp step mask selecting x >= 32
    r.masks.push(MaskGroup {
        components: vec![MaskComponent::new(MaskShape::Linear {
            from: [0.501, 0.5],
            to: [0.499, 0.5],
        })],
        ..Default::default()
    });
    let filters = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![make_blur_filter(
            FilterStage::Display,
            1,
            6,
            Some(0),
            MaskBlend::Kernel,
            true,
        )],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [4; 32],
        gpu_disabler: None,
    };
    let (out, _) = render_with_filters(
        &im,
        &r.checked().unwrap(),
        None,
        0,
        None,
        &filters,
        Cancel::NEVER,
    )
    .unwrap();
    // Every pixel on the right half (even x = 32 right next to black x = 31) must match deep interior x = 55!
    let border = out.pixels[16 * 64 + 32];
    let interior = out.pixels[16 * 64 + 55];
    for c in 0..3 {
        assert!(
            (border[c] - interior[c]).abs() < 1e-5,
            "mask-normalized kernel bled dark background into border pixel: {border:?} vs {interior:?}"
        );
    }
}

#[test]
fn export_spaces_share_identical_unclipped_rec2020_display_filter_input() {
    let mut im = synthetic_photo(32, 24);
    // Saturated red that goes out of sRGB gamut before the display filter
    let pixels = vec![[0.6, 0.01, 0.01]; 32 * 24];
    im.pixels = pixels.into();
    let r = Recipe {
        sharpening: 0.0,
        saturation: 0.8,
        ..Default::default()
    };
    // Display filter desaturates & scales into sRGB gamut so all 3 output spaces represent
    // the post-filter color without clipping. If sRGB had clipped BEFORE the display filter,
    // sRGB would disagree with Adobe RGB and ProPhoto.
    let filters = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "desat-1".into(),
            extension_id: "dev.test.desat".into(),
            filter_id: "desat".into(),
            filter_name: "Desat".into(),
            stage: FilterStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 3,
            hdr: true,
            content_digest: [3; 32],
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from([]),
            cpu: Arc::new(DesaturateKernel { amount: 0.6 }),
            gpu: empty_gpu(),
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [5; 32],
        gpu_disabler: None,
    };
    let valid = r.checked().unwrap();
    let (srgb_img, _) = render_export_with_filters(
        &im,
        &valid,
        None,
        0,
        OutputSpace::Srgb,
        &filters,
        Cancel::NEVER,
    )
    .unwrap();
    let (adobe_img, _) = render_export_with_filters(
        &im,
        &valid,
        None,
        0,
        OutputSpace::AdobeRgb,
        &filters,
        Cancel::NEVER,
    )
    .unwrap();
    let (pro_img, _) = render_export_with_filters(
        &im,
        &valid,
        None,
        0,
        OutputSpace::ProPhoto,
        &filters,
        Cancel::NEVER,
    )
    .unwrap();

    let to_rec2020 = |img: &crate::develop::ExportImage, space: OutputSpace| {
        let p = img.pixels()[0];
        let lin = [space.decode(p[0]), space.decode(p[1]), space.decode(p[2])];
        crate::color::rec2020::output_space_to_rec2020(space, lin)
    };
    let c_srgb = to_rec2020(&srgb_img, OutputSpace::Srgb);
    let c_adobe = to_rec2020(&adobe_img, OutputSpace::AdobeRgb);
    let c_pro = to_rec2020(&pro_img, OutputSpace::ProPhoto);
    for c in 0..3 {
        assert!(
            (c_srgb[c] - c_adobe[c]).abs() < 1e-4,
            "srgb vs adobe: {c_srgb:?} vs {c_adobe:?}"
        );
        assert!(
            (c_srgb[c] - c_pro[c]).abs() < 1e-4,
            "srgb vs prophoto: {c_srgb:?} vs {c_pro:?}"
        );
    }
}

#[test]
fn hdr_master_runs_display_and_finish_filters_and_preserves_values_above_white() {
    let mut im = synthetic_photo(32, 24);
    im.pixels = vec![[1.2, 1.0, 0.8]; 32 * 24].into();
    let mut r = Recipe {
        profile: Some(Arc::new(
            CameraProfile::camera_matrix_default(&im.metadata).unwrap(),
        )),
        exposure: 1.0,
        sharpening: 0.0,
        ..Default::default()
    };
    r.hdr.enabled = true;
    r.hdr.limit = 4.0;
    let valid = r.checked().unwrap();

    let empty = ResolvedFilters::none();
    let (base, _) = render_hdr_with_filters(&im, &valid, None, 0, &empty, Cancel::NEVER).unwrap();
    let filters = ResolvedFilters {
        is_hdr_edit: true,
        display: vec![make_point_filter(
            FilterStage::Display,
            [1.5, 1.5, 1.5],
            None,
            true,
        )],
        finish: vec![make_point_filter(
            FilterStage::Finish,
            [1.2, 1.2, 1.2],
            None,
            true,
        )],
        notices: Vec::new(),
        cache_key: [6; 32],
        gpu_disabler: None,
    };
    let (boosted, notices) =
        render_hdr_with_filters(&im, &valid, None, 0, &filters, Cancel::NEVER).unwrap();
    assert!(notices.is_empty());
    assert!(
        boosted.pixels[0][0] > base.pixels[0][0] * 1.4 && boosted.pixels[0][0] > 1.0,
        "HDR filter must preserve values > 1.0: base={:?}, boosted={:?}",
        base.pixels[0],
        boosted.pixels[0]
    );
}

#[test]
fn runtime_fault_skips_filter_cleanly_and_reports_notice() {
    let im = synthetic_photo(24, 16);
    let r = Recipe::default();
    let valid = r.checked().unwrap();
    let empty = ResolvedFilters::none();
    let (baseline, _) =
        render_with_filters(&im, &valid, None, 0, None, &empty, Cancel::NEVER).unwrap();

    let faulting = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "bad-1".into(),
            extension_id: "dev.bad.ext".into(),
            filter_id: "boom".into(),
            filter_name: "Boom".into(),
            stage: FilterStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: true,
            content_digest: [9; 32],
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from([]),
            cpu: Arc::new(FaultingKernel),
            gpu: empty_gpu(),
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [7; 32],
        gpu_disabler: None,
    };
    let (out, notices) =
        render_with_filters(&im, &valid, None, 0, None, &faulting, Cancel::NEVER).unwrap();
    assert_eq!(notices.len(), 1);
    assert_eq!(notices[0].kind, FilterNoticeKind::RuntimeFault);
    assert!(notices[0].message.contains("Boom failed"));
    for (a, b) in out.pixels.iter().zip(&baseline.pixels) {
        for c in 0..3 {
            assert!((a[c] - b[c]).abs() < 1e-4);
        }
    }
}

#[test]
fn fits_filters_rejects_low_storage_limit_excess_vram_work_cap_and_gpu_disabled() {
    use crate::develop::gpu::filters::{
        MAX_PREVIEW_FILTER_WORK, PREVIEW_FILTER_VRAM_CAP, REQUIRED_STORAGE_BUFFERS,
        fits_filters_for_limits,
    };

    let mut f = make_point_filter(FilterStage::Display, [1.0, 1.0, 1.0], None, true);
    f.num_buffers = 4;
    f.passes = vec![
        ResolvedPass {
            kind: FilterPassKind::Neighbourhood,
            reach: 16,
            scale_div: 1,
            inputs: vec![0],
            output: 1,
        },
        ResolvedPass {
            kind: FilterPassKind::Point,
            reach: 0,
            scale_div: 1,
            inputs: vec![1],
            output: usize::MAX,
        },
    ];
    let resolved = ResolvedFilters {
        is_hdr_edit: false,
        display: vec![f],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [1; 32],
        gpu_disabler: None,
    };

    let ok_limits = wgpu::Limits {
        max_storage_buffers_per_shader_stage: REQUIRED_STORAGE_BUFFERS,
        max_storage_buffer_binding_size: 512 << 20,
        max_buffer_size: 512 << 20,
        ..Default::default()
    };

    // Normal 1920x1080 preview fits comfortably.
    assert!(fits_filters_for_limits(
        &ok_limits,
        1920,
        1080,
        &resolved,
        0.5,
        PREVIEW_FILTER_VRAM_CAP,
        Some(MAX_PREVIEW_FILTER_WORK),
        0,
    ));

    // Adapter with < 7 storage buffers per shader stage must fall back to CPU.
    let mut low_storage = ok_limits.clone();
    low_storage.max_storage_buffers_per_shader_stage = 6;
    assert!(!fits_filters_for_limits(
        &low_storage,
        1920,
        1080,
        &resolved,
        0.5,
        PREVIEW_FILTER_VRAM_CAP,
        Some(MAX_PREVIEW_FILTER_WORK),
        0,
    ));

    // Unresized 61 MP preview with 4 full-res intermediate buffers exceeds 512 MiB preview VRAM cap.
    assert!(!fits_filters_for_limits(
        &ok_limits,
        9504,
        6336,
        &resolved,
        1.0,
        PREVIEW_FILTER_VRAM_CAP,
        Some(MAX_PREVIEW_FILTER_WORK),
        0,
    ));

    // Excessive per-dispatch work ceiling (`pixels * RM_MAX_ITERS > 6e9`) falls back to CPU.
    assert!(!fits_filters_for_limits(
        &ok_limits,
        2048,
        2048,
        &resolved,
        1.0,
        u64::MAX,
        Some(MAX_PREVIEW_FILTER_WORK),
        0,
    ));

    // Session-disabled filter on GPU must also decline.
    let mut disabled = resolved;
    disabled.display[0].gpu_disabled = true;
    assert!(!fits_filters_for_limits(
        &ok_limits,
        512,
        512,
        &disabled,
        1.0,
        PREVIEW_FILTER_VRAM_CAP,
        Some(MAX_PREVIEW_FILTER_WORK),
        0,
    ));
}

#[test]
fn sharpen_plus_div8_finish_region_seam_matches_full_render() {
    let im = synthetic_photo(197, 131);
    let r = Recipe {
        sharpening: 0.6,
        ..Default::default()
    };
    let valid = r.checked().unwrap();

    // Downsampled div=8 separable blur in Finish stage exercises the exact
    // upsample boundary margin (`src_div + src_div/2 - 1`) combined with sharpening.
    struct Div8BoxKernel;
    impl CpuFilterKernel for Div8BoxKernel {
        fn apply_tiled(
            &self,
            args: CpuApplyArgs<'_>,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, FilterFault> {
            let (w, h) = (args.width, args.height);
            let k = 8usize;
            let dw = w.div_ceil(k);
            let dh = h.div_ceil(k);
            let mut down = vec![0.0f32; dw * dh * 4];
            for gy in 0..dh {
                let y0 = gy * k;
                let y1 = ((gy + 1) * k).min(h);
                for gx in 0..dw {
                    let x0 = gx * k;
                    let x1 = ((gx + 1) * k).min(w);
                    let mut sum = [0.0f32; 3];
                    let cnt = ((x1 - x0) * (y1 - y0)) as f32;
                    for y in y0..y1 {
                        for x in x0..x1 {
                            let i = (y * w + x) * 4;
                            sum[0] += args.src[i];
                            sum[1] += args.src[i + 1];
                            sum[2] += args.src[i + 2];
                        }
                    }
                    let o = (gy * dw + gx) * 4;
                    down[o] = sum[0] / cnt;
                    down[o + 1] = sum[1] / cnt;
                    down[o + 2] = sum[2] / cnt;
                    down[o + 3] = 1.0;
                }
            }
            let mut blur = vec![0.0f32; dw * dh * 4];
            for gy in 0..dh {
                for gx in 0..dw {
                    let mut acc = [0.0f32; 3];
                    let mut cnt = 0.0f32;
                    for dx in -2i32..=2 {
                        let sx = (gx as i32 + dx).clamp(0, dw as i32 - 1) as usize;
                        let i = (gy * dw + sx) * 4;
                        acc[0] += down[i];
                        acc[1] += down[i + 1];
                        acc[2] += down[i + 2];
                        cnt += 1.0;
                    }
                    let o = (gy * dw + gx) * 4;
                    blur[o] = acc[0] / cnt;
                    blur[o + 1] = acc[1] / cnt;
                    blur[o + 2] = acc[2] / cnt;
                    blur[o + 3] = 1.0;
                }
            }
            // Bilinear upsample matching host resampling
            let mut out = vec![0.0f32; w * h * 4];
            for y in 0..h {
                let fy = (y as f32 + 0.5) / (k as f32) - 0.5;
                let y0 = (fy.floor() as i32).clamp(0, dh as i32 - 1) as usize;
                let y1 = (y0 + 1).min(dh - 1);
                let ty = (fy - fy.floor()).clamp(0.0, 1.0);
                for x in 0..w {
                    let fx = (x as f32 + 0.5) / (k as f32) - 0.5;
                    let x0 = (fx.floor() as i32).clamp(0, dw as i32 - 1) as usize;
                    let x1 = (x0 + 1).min(dw - 1);
                    let tx = (fx - fx.floor()).clamp(0.0, 1.0);
                    let o = (y * w + x) * 4;
                    for c in 0..3 {
                        let c00 = blur[(y0 * dw + x0) * 4 + c];
                        let c10 = blur[(y0 * dw + x1) * 4 + c];
                        let c01 = blur[(y1 * dw + x0) * 4 + c];
                        let c11 = blur[(y1 * dw + x1) * 4 + c];
                        let top = c00 + (c10 - c00) * tx;
                        let bot = c01 + (c11 - c01) * tx;
                        out[o + c] = top + (bot - top) * ty;
                    }
                    out[o + 3] = 1.0;
                }
            }
            Ok(out)
        }
    }

    let filters = ResolvedFilters {
        is_hdr_edit: false,
        display: Vec::new(),
        finish: vec![ResolvedFilter {
            instance_id: "div8-fin".into(),
            extension_id: "dev.test.ext".into(),
            filter_id: "div8".into(),
            filter_name: "Div8".into(),
            stage: FilterStage::Finish,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: true,
            content_digest: [0xD8; 32],
            num_buffers: 2,
            passes: vec![
                ResolvedPass {
                    kind: FilterPassKind::Horizontal,
                    reach: 2,
                    scale_div: 8,
                    inputs: vec![0],
                    output: 1,
                },
                ResolvedPass {
                    kind: FilterPassKind::Point,
                    reach: 0,
                    scale_div: 1,
                    inputs: vec![1],
                    output: usize::MAX,
                },
            ],
            params_bytes: Arc::from([]),
            cpu: Arc::new(Div8BoxKernel),
            gpu: empty_gpu(),
            gpu_disabled: false,
        }],
        notices: Vec::new(),
        cache_key: [0xD8; 32],
        gpu_disabler: None,
    };

    let (full, _) =
        render_with_filters(&im, &valid, None, 0, None, &filters, Cancel::NEVER).unwrap();
    let region = [59, 27, 64, 52];
    let (reg, _) =
        render_with_filters(&im, &valid, None, 0, Some(region), &filters, Cancel::NEVER).unwrap();
    for ry in 0..region[3] {
        for rx in 0..region[2] {
            let fp = full.pixels[((region[1] + ry) * full.width + (region[0] + rx)) as usize];
            let rp = reg.pixels[(ry * reg.width + rx) as usize];
            for c in 0..3 {
                assert!(
                    (fp[c] - rp[c]).abs() < 1e-5,
                    "seam mismatch at ({rx},{ry}) ch={c}: full={} reg={}",
                    fp[c],
                    rp[c]
                );
            }
        }
    }
}

#[test]
fn fast_reduced_decode_reports_full_photo_dimensions_in_filter_ctx() {
    use std::sync::Mutex;

    struct RecordPhotoSize(Arc<Mutex<Vec<[u32; 2]>>>);
    impl CpuFilterKernel for RecordPhotoSize {
        fn apply_tiled(
            &self,
            args: CpuApplyArgs<'_>,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, FilterFault> {
            self.0.lock().unwrap().push(args.photo_size);
            Ok(args.src.to_vec())
        }
    }

    let full = synthetic_photo(200, 100);
    let mut reduced = crate::develop::preview(&full, 100);
    reduced.fast = true;
    assert_eq!((reduced.width, reduced.height), (100, 50));

    let seen_full = Arc::new(Mutex::new(Vec::new()));
    let seen_fast = Arc::new(Mutex::new(Vec::new()));
    let make_filters = |sink: Arc<Mutex<Vec<[u32; 2]>>>| ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "rec-1".into(),
            extension_id: "dev.test.ext".into(),
            filter_id: "record".into(),
            filter_name: "Record".into(),
            stage: FilterStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: true,
            content_digest: [0x51; 32],
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from([]),
            cpu: Arc::new(RecordPhotoSize(sink)),
            gpu: empty_gpu(),
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0x51; 32],
        gpu_disabler: None,
    };

    let r = Recipe::default();
    let valid = r.checked().unwrap();
    let _ = render_with_filters(
        &full,
        &valid,
        None,
        0,
        None,
        &make_filters(seen_full.clone()),
        Cancel::NEVER,
    )
    .unwrap();
    let _ = render_with_filters(
        &reduced,
        &valid,
        None,
        0,
        None,
        &make_filters(seen_fast.clone()),
        Cancel::NEVER,
    )
    .unwrap();

    assert_eq!(seen_full.lock().unwrap().as_slice(), &[[200, 100]]);
    assert_eq!(seen_fast.lock().unwrap().as_slice(), &[[200, 100]]);

    // Odd-dimension half-decode (1003x668 -> 502x334) must report exact [1003, 668],
    // not [1003, 667] from single-axis scale division rounding.
    let mut odd_fast = synthetic_photo(502, 334);
    odd_fast.metadata.width = 1003;
    odd_fast.metadata.height = 668;
    odd_fast.fast = true;
    assert_eq!(
        crate::develop::filters::photo_dimensions(&odd_fast),
        [1003, 668]
    );
}

#[test]
fn subrect_cpu_display_filter_uses_full_frame_origin_and_size() {
    use std::sync::Mutex;
    #[derive(Debug)]
    struct RecordedFrame {
        origin: [u32; 2],
        full_size: [u32; 2],
        buf_w: usize,
        buf_h: usize,
    }
    struct RecordFrame(Arc<Mutex<Vec<RecordedFrame>>>);
    impl CpuFilterKernel for RecordFrame {
        fn apply_tiled(
            &self,
            args: CpuApplyArgs<'_>,
            _cancel: Cancel<'_>,
        ) -> Result<Vec<f32>, FilterFault> {
            self.0.lock().unwrap().push(RecordedFrame {
                origin: args.origin,
                full_size: args.full_size,
                buf_w: args.width,
                buf_h: args.height,
            });
            Ok(args.src.to_vec())
        }
    }

    // Large enough for `render_region_preview` to select a half-res pyramid level
    // and dispatch `LevelFrame::Subrect` onto the CPU fallback path.
    let im = synthetic_photo(640, 480);
    let r = Recipe {
        sharpening: 0.0,
        ..Default::default()
    };
    let seen = Arc::new(Mutex::new(Vec::new()));
    let filters = Arc::new(ResolvedFilters {
        is_hdr_edit: false,
        display: vec![ResolvedFilter {
            instance_id: "subrect-frame".into(),
            extension_id: "dev.test.subrect".into(),
            filter_id: "record-frame".into(),
            filter_name: "Record Frame".into(),
            stage: FilterStage::Display,
            mask_group: None,
            mask_amount: 1.0,
            mask_blend: MaskBlend::Auto,
            seed: 1,
            hdr: false,
            content_digest: [0x61; 32],
            num_buffers: 0,
            passes: vec![ResolvedPass {
                kind: FilterPassKind::Point,
                reach: 0,
                scale_div: 1,
                inputs: vec![0],
                output: usize::MAX,
            }],
            params_bytes: Arc::from([]),
            cpu: Arc::new(RecordFrame(seen.clone())),
            gpu: empty_gpu(),
            gpu_disabled: false,
        }],
        finish: Vec::new(),
        notices: Vec::new(),
        cache_key: [0x61; 32],
        gpu_disabler: None,
    });

    let mut renderer = PreviewRenderer::default();
    renderer.set_filters(filters);
    let _ = renderer
        .render_region_preview(&im, &r, [240, 180, 160, 120], Cancel::NEVER)
        .unwrap();

    let calls = seen.lock().unwrap();
    assert_eq!(calls.len(), 1, "expected one Display-stage call: {calls:?}");
    let RecordedFrame {
        origin,
        full_size,
        buf_w,
        buf_h,
    } = calls[0];
    assert!(
        origin[0] > 0 && origin[1] > 0,
        "off-origin Subrect must pass non-zero full-frame origin, got {origin:?}"
    );
    assert!(
        full_size[0] > buf_w as u32 && full_size[1] > buf_h as u32,
        "Subrect must pass full scaled frame size ({full_size:?}) > subrect buffer ({buf_w}x{buf_h})"
    );
}
