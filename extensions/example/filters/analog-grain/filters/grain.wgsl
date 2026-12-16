fn apply(px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let gx = ctx.origin.x + px.x;
    let gy = ctx.origin.y + px.y;
    let lum = clamp(rec2020_luminance(src), 0.0, 1.0);
    let resp = sample_curve(p.response, lum);
    let amp = (p.amount * 0.002) * resp;

    let n0 = (value_noise(gx, gy, ctx.seed) - 0.5) * 2.0;
    if p.monochrome != 0u {
        return vec4<f32>(src + vec3<f32>(n0 * amp), 1.0);
    }
    let n1 = (value_noise(gx, gy, ctx.seed + 1013u) - 0.5) * 2.0;
    let n2 = (value_noise(gx, gy, ctx.seed + 2027u) - 0.5) * 2.0;
    return vec4<f32>(src + vec3<f32>(n0, n1, n2) * amp, 1.0);
}
