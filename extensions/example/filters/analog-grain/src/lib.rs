use rawmakase_extension::export_filter;
use rawmakase_extension::filter::{FilterCtx, rec2020_luminance, sample_curve, value_noise};

#[repr(C)]
pub struct Params {
    amount: f32,
    monochrome: u32,
    response: [f32; 256],
}

fn run_pass(
    pass_index: u32,
    ctx: &FilterCtx,
    p: &Params,
    in0: &[[f32; 4]],
    _in1: Option<&[[f32; 4]]>,
    _in2: Option<&[[f32; 4]]>,
    _mask: Option<&[f32]>,
    out: &mut [[f32; 4]],
) -> i32 {
    if pass_index != 0 {
        return -1;
    }
    let w = ctx.buf_size[0];
    let h = ctx.buf_size[1];
    for py in 0..h {
        let gy = ctx.origin[1].wrapping_add(py);
        for px in 0..w {
            let gx = ctx.origin[0].wrapping_add(px);
            let idx = (py * w + px) as usize;
            let src = [in0[idx][0], in0[idx][1], in0[idx][2]];
            let lum = rec2020_luminance(src).clamp(0.0, 1.0);
            let resp = sample_curve(&p.response, lum);
            let amp = (p.amount * 0.002) * resp;
            let n0 = (value_noise(gx, gy, ctx.seed) - 0.5) * 2.0;
            if p.monochrome != 0 {
                let d = n0 * amp;
                out[idx] = [src[0] + d, src[1] + d, src[2] + d, 1.0];
            } else {
                let n1 = (value_noise(gx, gy, ctx.seed.wrapping_add(1013)) - 0.5) * 2.0;
                let n2 = (value_noise(gx, gy, ctx.seed.wrapping_add(2027)) - 0.5) * 2.0;
                out[idx] = [src[0] + n0 * amp, src[1] + n1 * amp, src[2] + n2 * amp, 1.0];
            }
        }
    }
    0
}

export_filter!(Params, run_pass);
