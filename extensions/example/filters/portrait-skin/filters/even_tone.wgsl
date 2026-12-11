fn to_premul_lab(_px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let m = sample_mask(0, 0);
    let lab = rec2020_to_oklab(src);
    return vec4<f32>(lab.x * m, lab.y * m, lab.z * m, m);
}

fn blur_h(_px: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_x);
    let sigma = max(f32(r) * 0.5, 0.5);
    var acc = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var dx = -r; dx <= r; dx = dx + 1) {
        let w = gaussian_weight(f32(dx), sigma);
        acc = acc + sample_in0(dx, 0) * w;
        wsum = wsum + w;
    }
    return acc / max(wsum, 1e-6);
}

fn blur_v(_px: vec2<u32>) -> vec4<f32> {
    let r = i32(ctx.reach_y);
    let sigma = max(f32(r) * 0.5, 0.5);
    var acc = vec4<f32>(0.0);
    var wsum = 0.0;
    for (var dy = -r; dy <= r; dy = dy + 1) {
        let w = gaussian_weight(f32(dy), sigma);
        acc = acc + sample_in0(0, dy) * w;
        wsum = wsum + w;
    }
    return acc / max(wsum, 1e-6);
}

fn composite(_px: vec2<u32>) -> vec4<f32> {
    let src = sample_in0(0, 0).rgb;
    let m = sample_mask(0, 0);
    let alpha = clamp(m * ctx.mask_amount, 0.0, 1.0);
    if alpha <= 0.0 {
        return vec4<f32>(src, 1.0);
    }

    let blurred = sample_in1(0, 0);
    let lab = rec2020_to_oklab(src);
    var mean_lab = lab;
    if blurred.w > 1e-4 {
        mean_lab = blurred.xyz / blurred.w;
    }

    let diff_l = abs(lab.x - mean_lab.x);
    let edge_keep = 1.0 / (1.0 + diff_l * diff_l * 80.0);
    let smooth_t = clamp(p.smoothing * 0.01, 0.0, 1.0) * edge_keep;
    let even_t = clamp(p.evenness * 0.01, 0.0, 1.0);

    let l_out = mix(lab.x, mean_lab.x, smooth_t);
    var a_out = mix(lab.y, mean_lab.y, even_t);
    var b_out = mix(lab.z, mean_lab.z, even_t);

    let rad = p.hue_shift * 0.01745329252;
    let c = cos(rad);
    let s = sin(rad);
    let a_rot = a_out * c - b_out * s;
    let b_rot = a_out * s + b_out * c;

    let edited = oklab_to_rec2020(vec3<f32>(l_out, a_rot, b_rot));
    let out_rgb = mix(src, edited, alpha);
    return vec4<f32>(out_rgb, 1.0);
}
