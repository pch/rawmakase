use rawmakase_extension::export_filter;
use rawmakase_extension::filter::{
    FilterCtx, gaussian_weight, mix, oklab_to_rec2020, rec2020_to_oklab, sample_clamped,
    sample_mask_clamped,
};

#[repr(C)]
pub struct Params {
    smoothing: f32,
    evenness: f32,
    hue_shift: f32,
}

fn run_pass(
    pass_index: u32,
    ctx: &FilterCtx,
    p: &Params,
    in0: &[[f32; 4]],
    in1: Option<&[[f32; 4]]>,
    _in2: Option<&[[f32; 4]]>,
    mask: Option<&[f32]>,
    out: &mut [[f32; 4]],
) -> i32 {
    let w = ctx.buf_size[0] as i32;
    let h = ctx.buf_size[1] as i32;

    match pass_index {
        0 => {
            for py in 0..h {
                for px in 0..w {
                    let idx = (py * w + px) as usize;
                    let src = in0[idx];
                    let m = sample_mask_clamped(mask, ctx, px, py, 0, 0);
                    let lab = rec2020_to_oklab([src[0], src[1], src[2]]);
                    out[idx] = [lab[0] * m, lab[1] * m, lab[2] * m, m];
                }
            }
            0
        }
        1 => {
            let r = ctx.reach_x as i32;
            let sigma = (r as f32 * 0.5).max(0.5);
            for py in 0..h {
                for px in 0..w {
                    let mut acc = [0.0f32; 4];
                    let mut wsum = 0.0f32;
                    for dx in -r..=r {
                        let weight = gaussian_weight(dx as f32, sigma);
                        let s = sample_clamped(in0, ctx, px, py, dx, 0);
                        for c in 0..4 {
                            acc[c] += s[c] * weight;
                        }
                        wsum += weight;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    out[(py * w + px) as usize] =
                        [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
                }
            }
            0
        }
        2 => {
            let r = ctx.reach_y as i32;
            let sigma = (r as f32 * 0.5).max(0.5);
            for py in 0..h {
                for px in 0..w {
                    let mut acc = [0.0f32; 4];
                    let mut wsum = 0.0f32;
                    for dy in -r..=r {
                        let weight = gaussian_weight(dy as f32, sigma);
                        let s = sample_clamped(in0, ctx, px, py, 0, dy);
                        for c in 0..4 {
                            acc[c] += s[c] * weight;
                        }
                        wsum += weight;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    out[(py * w + px) as usize] =
                        [acc[0] * inv, acc[1] * inv, acc[2] * inv, acc[3] * inv];
                }
            }
            0
        }
        3 => {
            let Some(blur) = in1 else { return -1 };
            let rad = p.hue_shift * 0.017_453_292_52;
            let cos_r = rad.cos();
            let sin_r = rad.sin();
            for py in 0..h {
                for px in 0..w {
                    let idx = (py * w + px) as usize;
                    let src = [in0[idx][0], in0[idx][1], in0[idx][2]];
                    let m = sample_mask_clamped(mask, ctx, px, py, 0, 0);
                    let alpha = (m * ctx.mask_amount).clamp(0.0, 1.0);
                    if alpha <= 0.0 {
                        out[idx] = [src[0], src[1], src[2], 1.0];
                        continue;
                    }

                    let b = blur[idx];
                    let lab = rec2020_to_oklab(src);
                    let mean_lab = if b[3] > 1e-4 {
                        [b[0] / b[3], b[1] / b[3], b[2] / b[3]]
                    } else {
                        lab
                    };

                    let diff_l = (lab[0] - mean_lab[0]).abs();
                    let edge_keep = 1.0 / (1.0 + diff_l * diff_l * 80.0);
                    let smooth_t = (p.smoothing * 0.01).clamp(0.0, 1.0) * edge_keep;
                    let even_t = (p.evenness * 0.01).clamp(0.0, 1.0);

                    let l_out = mix(lab[0], mean_lab[0], smooth_t);
                    let a_out = mix(lab[1], mean_lab[1], even_t);
                    let b_out = mix(lab[2], mean_lab[2], even_t);

                    let a_rot = a_out * cos_r - b_out * sin_r;
                    let b_rot = a_out * sin_r + b_out * cos_r;

                    let edited = oklab_to_rec2020([l_out, a_rot, b_rot]);
                    out[idx] = [
                        mix(src[0], edited[0], alpha),
                        mix(src[1], edited[1], alpha),
                        mix(src[2], edited[2], alpha),
                        1.0,
                    ];
                }
            }
            0
        }
        _ => -1,
    }
}

export_filter!(Params, run_pass);
