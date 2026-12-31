//! Preprocessing and postprocessing for Depth Anything V2 Small.
//!
//! Input: 8-bit sRGB RGB pixels (`width × height × 3`).
//! Resize: aspect-preserving to a multiple of [`PATCH_SIZE`] (`14`) with the
//! shorter edge targeting [`TARGET_SHORT_EDGE`] (`770`) and the longer edge
//! capped at [`MAX_LONG_EDGE`] (`1274`), so panoramas stay bounded in memory
//! and latency.
//! Normalization: ImageNet `mean = [0.485, 0.456, 0.406]`,
//! `std = [0.229, 0.224, 0.225]` in planar `[1, 3, H, W]` `f32`.
//! Output: Depth Anything V2 predicts relative inverse depth (disparity: larger
//! values are closer to the camera). [`disparity_to_depth_u16`] normalizes the
//! finite range to `[0, 65535]` with `0` = Near and `65535` = Far, matching
//! Lightroom's Near-to-Far depth range convention.

/// ViT patch stride required by DINOv2 / Depth Anything V2.
pub const PATCH_SIZE: usize = 14;
/// Shorter-edge target (`770 = 55 × 14`). The model's own `preprocessor_config.json`
/// asks for `518`, but the network takes any multiple of [`PATCH_SIZE`]. Compared by
/// eye on real photos, `770` keeps more hair strands and finer edges while the depth
/// order stays the same, for about three times the inference time. `1036` took over
/// twice as long again and began to lose parts of faces.
pub const TARGET_SHORT_EDGE: usize = 770;
/// Upper bound on the longer edge (`1274 = 91 × 14`). It bounds memory and time for
/// wide images, and is the largest multiple of [`PATCH_SIZE`] within the 1280-pixel
/// photo the app passes in, so a wide photo is never enlarged for the model.
pub const MAX_LONG_EDGE: usize = 1274;
/// Minimum edge (`28 = 2 × 14`).
pub const MIN_EDGE: usize = 28;

/// ImageNet per-channel mean applied to sRGB `[0, 1]`.
pub const MEAN: [f32; 3] = [0.485, 0.456, 0.406];
/// ImageNet per-channel standard deviation applied to sRGB `[0, 1]`.
pub const STD: [f32; 3] = [0.229, 0.224, 0.225];
/// Power curve applied to normalized disparity before inverting to Near-to-Far
/// depth (`1 - t^DISPARITY_GAMMA`). Because relative disparity scales as `1 / z`,
/// linear inversion compresses midground and distant layers into the top 10–15%
/// of the slider whenever a close foreground element is present. A gamma of
/// `0.55` spreads midground and far planes across the slider while remaining
/// strictly monotonic and scene-independent.
pub const DISPARITY_GAMMA: f32 = 0.55;

/// Computes the `(width, height)` tensor dimensions for an input image of
/// `src_w × src_h`: aspect-preserving, both multiples of [`PATCH_SIZE`],
/// targeting [`TARGET_SHORT_EDGE`] on the shorter side and capping the longer
/// side at [`MAX_LONG_EDGE`].
pub fn model_dimensions(src_w: u32, src_h: u32) -> (usize, usize) {
    let w = src_w.max(1) as f64;
    let h = src_h.max(1) as f64;
    let short = w.min(h);
    let long = w.max(h);
    let scale = (TARGET_SHORT_EDGE as f64 / short).min(MAX_LONG_EDGE as f64 / long);
    let snap = |v: f64| -> usize {
        let rounded = ((v / PATCH_SIZE as f64).round() as usize) * PATCH_SIZE;
        rounded.clamp(MIN_EDGE, MAX_LONG_EDGE)
    };
    (snap(w * scale), snap(h * scale))
}

/// Resizes 8-bit sRGB `rgb` (`src_w × src_h × 3`) with bilinear interpolation
/// to `dst_w × dst_h` and normalizes into a planar `[3, dst_h, dst_w]` `f32`
/// tensor with ImageNet mean and std.
pub fn prepare_tensor(rgb: &[u8], src_w: u32, src_h: u32, dst_w: usize, dst_h: usize) -> Vec<f32> {
    let sw = src_w as usize;
    let sh = src_h as usize;
    let plane = dst_w * dst_h;
    let mut out = vec![0f32; 3 * plane];
    let expected_rgb = sw.checked_mul(sh).and_then(|n| n.checked_mul(3));
    if sw == 0 || sh == 0 || dst_w == 0 || dst_h == 0 || expected_rgb.is_none_or(|n| rgb.len() < n)
    {
        return out;
    }
    let scale_x = sw as f32 / dst_w as f32;
    let scale_y = sh as f32 / dst_h as f32;
    let inv255 = 1.0 / 255.0;
    let inv_std = [1.0 / STD[0], 1.0 / STD[1], 1.0 / STD[2]];

    for dy in 0..dst_h {
        let fy = ((dy as f32 + 0.5) * scale_y - 0.5).clamp(0.0, (sh - 1) as f32);
        let y0 = fy.floor() as usize;
        let y1 = (y0 + 1).min(sh - 1);
        let wy = fy - y0 as f32;
        let row0 = y0 * sw * 3;
        let row1 = y1 * sw * 3;

        for dx in 0..dst_w {
            let fx = ((dx as f32 + 0.5) * scale_x - 0.5).clamp(0.0, (sw - 1) as f32);
            let x0 = fx.floor() as usize;
            let x1 = (x0 + 1).min(sw - 1);
            let wx = fx - x0 as f32;

            let i00 = row0 + x0 * 3;
            let i10 = row0 + x1 * 3;
            let i01 = row1 + x0 * 3;
            let i11 = row1 + x1 * 3;

            let idx = dy * dst_w + dx;
            for c in 0..3 {
                let top = rgb[i00 + c] as f32 + (rgb[i10 + c] as f32 - rgb[i00 + c] as f32) * wx;
                let bot = rgb[i01 + c] as f32 + (rgb[i11 + c] as f32 - rgb[i01 + c] as f32) * wx;
                let val = (top + (bot - top) * wy) * inv255;
                out[c * plane + idx] = (val - MEAN[c]) * inv_std[c];
            }
        }
    }
    out
}

/// Converts raw relative inverse depth (disparity: larger = closer) into a
/// normalized 16-bit depth map where `0` is Near (`0.0`) and `65535` is Far (`1.0`).
///
/// Non-finite samples are clamped to the midpoint (`32768`). If all finite
/// samples are effectively equal (a completely flat scene), returns mid-depth.
pub fn disparity_to_depth_u16(disparity: &[f32]) -> Vec<u16> {
    let mut min_d = f32::INFINITY;
    let mut max_d = f32::NEG_INFINITY;
    for &d in disparity {
        if d.is_finite() {
            if d < min_d {
                min_d = d;
            }
            if d > max_d {
                max_d = d;
            }
        }
    }
    let span = max_d - min_d;
    if !span.is_finite() || span <= 1e-6 {
        return vec![32_768u16; disparity.len()];
    }
    let inv_span = 1.0 / span;
    disparity
        .iter()
        .map(|&d| {
            if !d.is_finite() {
                32_768
            } else {
                // Invert disparity with a perceptual power curve so Near
                // (highest disparity) -> 0.0 and Far (lowest) -> 1.0 without
                // cramping midground and distant planes against 1.0.
                let norm = ((d - min_d) * inv_span).clamp(0.0, 1.0);
                let near_to_far = (1.0 - norm.powf(DISPARITY_GAMMA)).clamp(0.0, 1.0);
                (near_to_far * 65_535.0).round() as u16
            }
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn model_dimensions_are_multiples_of_14_and_preserve_aspect() {
        // 3:2 landscape -> the full short edge, not held back by the long-edge cap
        let (w, h) = model_dimensions(6000, 4000);
        assert_eq!(w % PATCH_SIZE, 0);
        assert_eq!(h % PATCH_SIZE, 0);
        assert_eq!(h, TARGET_SHORT_EDGE);
        assert!((w as f32 / h as f32 - 1.5).abs() < 0.05, "{w}x{h}");

        // 2:3 portrait -> the full short edge wide
        let (w, h) = model_dimensions(4000, 6000);
        assert_eq!(w % PATCH_SIZE, 0);
        assert_eq!(h % PATCH_SIZE, 0);
        assert_eq!(w, TARGET_SHORT_EDGE);

        // Ultrawide panorama -> long edge capped at MAX_LONG_EDGE
        let (w, h) = model_dimensions(10000, 2000);
        assert_eq!(w % PATCH_SIZE, 0);
        assert_eq!(h % PATCH_SIZE, 0);
        assert_eq!(w, MAX_LONG_EDGE);
        assert!(h >= MIN_EDGE);
    }

    #[test]
    fn disparity_inverts_to_near_zero_and_far_max() {
        // High disparity = near (0), low disparity = far (65535), with
        // perceptual gamma spreading lower disparities away from 65535.
        let out = disparity_to_depth_u16(&[10.0, 6.0, 2.0]);
        assert_eq!(out[0], 0);
        let expected_mid = ((1.0 - 0.5f32.powf(DISPARITY_GAMMA)) * 65_535.0).round() as u16;
        assert_eq!(out[1], expected_mid);
        assert!(out[1] > 0 && out[1] < 32_768);
        assert_eq!(out[2], 65_535);
    }

    #[test]
    fn flat_or_non_finite_disparity_produces_mid_depth() {
        assert_eq!(disparity_to_depth_u16(&[5.0, 5.0, 5.0]), vec![32_768; 3]);
        assert_eq!(disparity_to_depth_u16(&[f32::NAN]), vec![32_768]);
    }

    #[test]
    fn prepare_tensor_normalizes_uniform_image() {
        let rgb = [128u8, 64, 255].repeat(4);
        let t = prepare_tensor(&rgb, 2, 2, 2, 2);
        assert_eq!(t.len(), 3 * 4);
        let expected_r = (128.0 / 255.0 - MEAN[0]) / STD[0];
        let expected_g = (64.0 / 255.0 - MEAN[1]) / STD[1];
        let expected_b = (1.0 - MEAN[2]) / STD[2];
        assert!((t[0] - expected_r).abs() < 1e-5);
        assert!((t[4] - expected_g).abs() < 1e-5);
        assert!((t[8] - expected_b).abs() < 1e-5);
    }
}
