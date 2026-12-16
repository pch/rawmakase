//! Deterministic box-average downsampling (in-bounds partial edge count) and
//! pixel-center bilinear upsampling shared between CPU WASM and GPU WGSL.

/// Computes the effective divisor `eff_div` and clamped active reach at
/// `render_scale` for a pass declared with `(scale_div, reach)`.
pub fn eff_div_and_reach(scale_div: u32, reach: u32, render_scale: f32) -> (u32, u32) {
    let eff_div = if scale_div <= 1 {
        1
    } else {
        let raw = (scale_div as f32 * render_scale).floor().max(1.0);
        let shift = raw.log2().floor() as u32;
        (1u32 << shift).clamp(1, scale_div)
    };
    let active_reach = if reach == 0 {
        0
    } else {
        let rel_scale = (scale_div as f32 * render_scale) / (eff_div as f32);
        (reach as f32 * rel_scale).ceil().max(1.0) as u32
    };
    (eff_div, active_reach)
}

/// Box-downsamples an RGBA `f32` buffer by integer ratio `k` (`2`, `4`, or `8`),
/// averaging only in-bounds pixels for partial edge cells.
pub fn downsample_rgba(src: &[f32], sw: usize, sh: usize, k: usize) -> (Vec<f32>, usize, usize) {
    let dw = sw.div_ceil(k);
    let dh = sh.div_ceil(k);
    let mut dst = vec![0.0f32; dw * dh * 4];
    for gy in 0..dh {
        let y0 = gy * k;
        let y1 = (y0 + k).min(sh);
        for gx in 0..dw {
            let x0 = gx * k;
            let x1 = (x0 + k).min(sw);
            let mut acc = [0.0f32; 4];
            let count = ((x1 - x0) * (y1 - y0)) as f32;
            for y in y0..y1 {
                let row = y * sw;
                for x in x0..x1 {
                    let i = (row + x) * 4;
                    acc[0] += src[i];
                    acc[1] += src[i + 1];
                    acc[2] += src[i + 2];
                    acc[3] += src[i + 3];
                }
            }
            let inv = 1.0 / count;
            let o = (gy * dw + gx) * 4;
            dst[o] = acc[0] * inv;
            dst[o + 1] = acc[1] * inv;
            dst[o + 2] = acc[2] * inv;
            dst[o + 3] = acc[3] * inv;
        }
    }
    (dst, dw, dh)
}

/// Box-downsamples a single-channel `f32` mask buffer by integer ratio `k`,
/// averaging only in-bounds pixels for partial edge cells.
pub fn downsample_mask(src: &[f32], sw: usize, sh: usize, k: usize) -> (Vec<f32>, usize, usize) {
    let dw = sw.div_ceil(k);
    let dh = sh.div_ceil(k);
    let mut dst = vec![0.0f32; dw * dh];
    for gy in 0..dh {
        let y0 = gy * k;
        let y1 = (y0 + k).min(sh);
        for gx in 0..dw {
            let x0 = gx * k;
            let x1 = (x0 + k).min(sw);
            let mut sum = 0.0f32;
            for y in y0..y1 {
                let row = y * sw;
                for x in x0..x1 {
                    sum += src[row + x];
                }
            }
            dst[gy * dw + gx] = sum / ((x1 - x0) * (y1 - y0)) as f32;
        }
    }
    (dst, dw, dh)
}

/// Bilinearly upsamples an RGBA `f32` buffer from `(sw, sh)` to `(dw, dh)` at
/// integer scale ratio `k`, matching pixel-center sampling clamped to `[0, sw - 1]`.
pub fn upsample_rgba(
    src: &[f32],
    sw: usize,
    sh: usize,
    dw: usize,
    dh: usize,
    k: usize,
) -> Vec<f32> {
    let mut dst = vec![0.0f32; dw * dh * 4];
    let inv_k = 1.0 / (k as f32);
    let max_x = (sw.saturating_sub(1)) as isize;
    let max_y = (sh.saturating_sub(1)) as isize;
    for y in 0..dh {
        let fy = (y as f32 + 0.5) * inv_k - 0.5;
        let y0 = (fy.floor() as isize).clamp(0, max_y);
        let y1 = (y0 + 1).clamp(0, max_y);
        let ty = (fy - y0 as f32).clamp(0.0, 1.0);
        let r0 = y0 as usize * sw;
        let r1 = y1 as usize * sw;
        for x in 0..dw {
            let fx = (x as f32 + 0.5) * inv_k - 0.5;
            let x0 = (fx.floor() as isize).clamp(0, max_x);
            let x1 = (x0 + 1).clamp(0, max_x);
            let tx = (fx - x0 as f32).clamp(0.0, 1.0);
            let i00 = (r0 + x0 as usize) * 4;
            let i10 = (r0 + x1 as usize) * 4;
            let i01 = (r1 + x0 as usize) * 4;
            let i11 = (r1 + x1 as usize) * 4;
            let o = (y * dw + x) * 4;
            for c in 0..4 {
                let top = src[i00 + c] + (src[i10 + c] - src[i00 + c]) * tx;
                let bot = src[i01 + c] + (src[i11 + c] - src[i01 + c]) * tx;
                dst[o + c] = top + (bot - top) * ty;
            }
        }
    }
    dst
}
