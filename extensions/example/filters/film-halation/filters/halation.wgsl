fn extract_bright(_px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let lum = rec2020_luminance(src);
    let excess = max(lum - p.threshold, 0.0);
    let tint_rec2020 = srgb_to_rec2020(p.tint.rgb);
    return vec4<f32>(tint_rec2020 * excess, 1.0);
}

fn blur_h(_px: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_x);
    let sigma = max(f32(r) * 0.45, 0.5);
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dx = -r; dx <= r; dx = dx + 1) {
        let w = gaussian_weight(f32(dx), sigma);
        acc = acc + sample_in0(dx, 0).rgb * w;
        wsum = wsum + w;
    }
    return vec4<f32>(acc / max(wsum, 1e-6), 1.0);
}

fn blur_v(_px: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_y);
    let sigma = max(f32(r) * 0.45, 0.5);
    var acc = vec3<f32>(0.0);
    var wsum = 0.0;
    for (var dy = -r; dy <= r; dy = dy + 1) {
        let w = gaussian_weight(f32(dy), sigma);
        acc = acc + sample_in0(0, dy).rgb * w;
        wsum = wsum + w;
    }
    return vec4<f32>(acc / max(wsum, 1e-6), 1.0);
}

fn composite(_px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let glow = sample_in1(0, 0).rgb;
    let strength = clamp(p.amount * 0.01, 0.0, 2.0);
    return vec4<f32>(src + glow * strength, 1.0);
}
