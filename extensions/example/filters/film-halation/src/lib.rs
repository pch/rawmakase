use rawmakase_extension::export_filter;
use rawmakase_extension::filter::{
    FilterCtx, gaussian_weight, rec2020_luminance, sample_clamped, srgb_to_rec2020,
};

#[repr(C, align(16))]
pub struct Params {
    amount: f32,
    threshold: f32,
    _pad0: [f32; 2],
    tint: [f32; 4],
}

fn run_pass(
    pass_index: u32,
    ctx: &FilterCtx,
    p: &Params,
    in0: &[[f32; 4]],
    in1: Option<&[[f32; 4]]>,
    _in2: Option<&[[f32; 4]]>,
    _mask: Option<&[f32]>,
    out: &mut [[f32; 4]],
) -> i32 {
    let w = ctx.buf_size[0] as i32;
    let h = ctx.buf_size[1] as i32;

    match pass_index {
        0 => {
            let tint = srgb_to_rec2020([p.tint[0], p.tint[1], p.tint[2]]);
            for i in 0..out.len() {
                let src = [in0[i][0], in0[i][1], in0[i][2]];
                let lum = rec2020_luminance(src);
                let excess = (lum - p.threshold).max(0.0);
                out[i] = [tint[0] * excess, tint[1] * excess, tint[2] * excess, 1.0];
            }
            0
        }
        1 => {
            let r = ctx.reach_x as i32;
            let sigma = (r as f32 * 0.45).max(0.5);
            for py in 0..h {
                for px in 0..w {
                    let mut acc = [0.0f32; 3];
                    let mut wsum = 0.0f32;
                    for dx in -r..=r {
                        let weight = gaussian_weight(dx as f32, sigma);
                        let s = sample_clamped(in0, ctx, px, py, dx, 0);
                        acc[0] += s[0] * weight;
                        acc[1] += s[1] * weight;
                        acc[2] += s[2] * weight;
                        wsum += weight;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    out[(py * w + px) as usize] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, 1.0];
                }
            }
            0
        }
        2 => {
            let r = ctx.reach_y as i32;
            let sigma = (r as f32 * 0.45).max(0.5);
            for py in 0..h {
                for px in 0..w {
                    let mut acc = [0.0f32; 3];
                    let mut wsum = 0.0f32;
                    for dy in -r..=r {
                        let weight = gaussian_weight(dy as f32, sigma);
                        let s = sample_clamped(in0, ctx, px, py, 0, dy);
                        acc[0] += s[0] * weight;
                        acc[1] += s[1] * weight;
                        acc[2] += s[2] * weight;
                        wsum += weight;
                    }
                    let inv = 1.0 / wsum.max(1e-6);
                    out[(py * w + px) as usize] = [acc[0] * inv, acc[1] * inv, acc[2] * inv, 1.0];
                }
            }
            0
        }
        3 => {
            let Some(glow) = in1 else { return -1 };
            let strength = (p.amount * 0.01).clamp(0.0, 2.0);
            for i in 0..out.len() {
                let s = in0[i];
                let g = glow[i];
                out[i] = [
                    s[0] + g[0] * strength,
                    s[1] + g[1] * strength,
                    s[2] + g[2] * strength,
                    1.0,
                ];
            }
            0
        }
        _ => -1,
    }
}

export_filter!(Params, run_pass);
