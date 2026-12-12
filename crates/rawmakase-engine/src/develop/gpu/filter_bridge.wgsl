// Host bridge, color-space conversion, resampling, mask extraction, and auto-blend
// compute passes for GPU extension filters (`gpu/filters.rs`).
//
// Matrices match `rawmakase_model::color::rec2020` and transfer curves match
// `OutputSpace` / `present_hdr.wgsl` / `export_finish.wgsl`.

struct BridgeParams {
    width: u32,
    height: u32,
    dst_width: u32,
    dst_height: u32,
    // 0 = linear Rec.2020 passthrough, 1 = sRGB, 2 = Adobe RGB, 3 = ProPhoto (ROMM),
    // 4 = HDR linear ProPhoto (unclipped), 5 = HDR extended-sRGB-encoded ProPhoto.
    mode: u32,
    // In `rgba4_to_rgb3` with `mode == 1`: 1 writes ROMM ProPhoto into `out_f32[3*(n+i)..]`.
    write_judged: u32,
    scale_div: u32,
    mask_groups: u32,
    mask_slot: u32,
    mask_amount: f32,
    packed_u8_mask: u32,
    f32_offset: u32,
}

@group(0) @binding(0) var<uniform> p: BridgeParams;
@group(0) @binding(1) var<storage, read> in_f32: array<f32>;
@group(0) @binding(2) var<storage, read> in_rgba: array<vec4<f32>>;
@group(0) @binding(3) var<storage, read> in_rgba2: array<vec4<f32>>;
@group(0) @binding(4) var<storage, read> in_u32: array<u32>;
@group(0) @binding(5) var<storage, read_write> out_f32: array<f32>;
@group(0) @binding(6) var<storage, read_write> out_rgba: array<vec4<f32>>;
@group(0) @binding(7) var<storage, read_write> out_u32: array<u32>;

const ADOBE_GAMMA: f32 = 563.0 / 256.0;
const ROMM_LINEAR: f32 = 1.0 / 512.0;
const ROMM_ENCODED: f32 = 1.0 / 32.0;

fn power(base: f32, exponent: f32) -> f32 {
    if base <= 0.0 {
        return 0.0;
    }
    return pow(base, exponent);
}

fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}

fn srgb_encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        return 12.92 * v;
    }
    return 1.055 * power(v, 1.0 / 2.4) - 0.055;
}

fn adobe_decode(v: f32) -> f32 {
    return power(v, ADOBE_GAMMA);
}

fn adobe_encode(v: f32) -> f32 {
    return power(v, 1.0 / ADOBE_GAMMA);
}

fn prophoto_decode(v: f32) -> f32 {
    if v < ROMM_ENCODED {
        return v / 16.0;
    }
    return power(v, 1.8);
}

fn prophoto_encode(v: f32) -> f32 {
    if v < ROMM_LINEAR {
        return 16.0 * v;
    }
    return power(v, 1.0 / 1.8);
}

fn srgb_to_rec2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.627403896 * c.r + 0.329283038 * c.g + 0.043313066 * c.b,
        0.069097289 * c.r + 0.919540395 * c.g + 0.011362316 * c.b,
        0.016391439 * c.r + 0.088013308 * c.g + 0.895595253 * c.b,
    );
}

fn rec2020_to_srgb(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.660491002 * c.r - 0.587641139 * c.g - 0.072849863 * c.b,
        -0.124550475 * c.r + 1.132899897 * c.g - 0.008349423 * c.b,
        -0.018150763 * c.r - 0.100578898 * c.g + 1.118729661 * c.b,
    );
}

fn adobe_to_rec2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.877333842 * c.r + 0.077493707 * c.g + 0.045172452 * c.b,
        0.096622591 * c.r + 0.891527320 * c.g + 0.011850088 * c.b,
        0.022921063 * c.r + 0.043036685 * c.g + 0.934042252 * c.b,
    );
}

fn rec2020_to_adobe(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.151978395 * c.r - 0.097503055 * c.g - 0.054475339 * c.b,
        -0.124550475 * c.r + 1.132899897 * c.g - 0.008349423 * c.b,
        -0.022530383 * c.r - 0.049806507 * c.g + 1.072336890 * c.b,
    );
}

fn prophoto_to_rec2020(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        1.200676491 * c.r - 0.057464141 * c.g - 0.143130578 * c.b,
        -0.069923905 * c.r + 1.080593300 * c.g - 0.010682293 * c.b,
        0.005535414 * c.r - 0.040767647 * c.g + 1.035017928 * c.b,
    );
}

fn rec2020_to_prophoto(c: vec3<f32>) -> vec3<f32> {
    return vec3<f32>(
        0.835170377 * c.r + 0.048789214 * c.g + 0.115997604 * c.b,
        0.054019759 * c.r + 0.928933764 * c.g + 0.017057697 * c.b,
        -0.002338854 * c.r + 0.036328236 * c.g + 0.966218343 * c.b,
    );
}

@compute @workgroup_size(16, 16)
fn rgb3_to_rgba4(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height {
        return;
    }
    let idx = id.y * p.width + id.x;
    let base = p.f32_offset + idx * 3u;
    let raw = vec3<f32>(in_f32[base], in_f32[base + 1u], in_f32[base + 2u]);
    var rec = raw;
    if p.mode == 1u {
        let c = clamp(raw, vec3<f32>(0.0), vec3<f32>(1.0));
        rec = srgb_to_rec2020(vec3<f32>(srgb_decode(c.r), srgb_decode(c.g), srgb_decode(c.b)));
    } else if p.mode == 2u {
        let c = clamp(raw, vec3<f32>(0.0), vec3<f32>(1.0));
        rec = adobe_to_rec2020(vec3<f32>(adobe_decode(c.r), adobe_decode(c.g), adobe_decode(c.b)));
    } else if p.mode == 3u {
        let c = clamp(raw, vec3<f32>(0.0), vec3<f32>(1.0));
        rec = prophoto_to_rec2020(vec3<f32>(prophoto_decode(c.r), prophoto_decode(c.g), prophoto_decode(c.b)));
    } else if p.mode == 4u {
        rec = prophoto_to_rec2020(raw);
    } else if p.mode == 5u {
        let lin = vec3<f32>(
            srgb_decode(max(raw.r, 0.0)),
            srgb_decode(max(raw.g, 0.0)),
            srgb_decode(max(raw.b, 0.0)),
        );
        rec = prophoto_to_rec2020(lin);
    }
    out_rgba[idx] = vec4<f32>(rec, 1.0);
}

@compute @workgroup_size(16, 16)
fn rgba4_to_rgb3(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height {
        return;
    }
    let idx = id.y * p.width + id.x;
    let rec = in_rgba[idx].rgb;
    var encoded = rec;
    if p.mode == 1u {
        let lin = rec2020_to_srgb(rec);
        encoded = vec3<f32>(
            clamp(srgb_encode(clamp(lin.r, 0.0, 1.0)), 0.0, 1.0),
            clamp(srgb_encode(clamp(lin.g, 0.0, 1.0)), 0.0, 1.0),
            clamp(srgb_encode(clamp(lin.b, 0.0, 1.0)), 0.0, 1.0),
        );
        if p.write_judged != 0u {
            let pro = rec2020_to_prophoto(rec);
            let romm = vec3<f32>(
                clamp(prophoto_encode(clamp(pro.r, 0.0, 1.0)), 0.0, 1.0),
                clamp(prophoto_encode(clamp(pro.g, 0.0, 1.0)), 0.0, 1.0),
                clamp(prophoto_encode(clamp(pro.b, 0.0, 1.0)), 0.0, 1.0),
            );
            let n = p.width * p.height;
            let jbase = (n + idx) * 3u;
            out_f32[jbase] = romm.r;
            out_f32[jbase + 1u] = romm.g;
            out_f32[jbase + 2u] = romm.b;
        }
    } else if p.mode == 2u {
        let lin = rec2020_to_adobe(rec);
        encoded = vec3<f32>(
            clamp(adobe_encode(clamp(lin.r, 0.0, 1.0)), 0.0, 1.0),
            clamp(adobe_encode(clamp(lin.g, 0.0, 1.0)), 0.0, 1.0),
            clamp(adobe_encode(clamp(lin.b, 0.0, 1.0)), 0.0, 1.0),
        );
    } else if p.mode == 3u {
        let lin = rec2020_to_prophoto(rec);
        encoded = vec3<f32>(
            clamp(prophoto_encode(clamp(lin.r, 0.0, 1.0)), 0.0, 1.0),
            clamp(prophoto_encode(clamp(lin.g, 0.0, 1.0)), 0.0, 1.0),
            clamp(prophoto_encode(clamp(lin.b, 0.0, 1.0)), 0.0, 1.0),
        );
    } else if p.mode == 4u {
        encoded = rec2020_to_prophoto(rec);
    } else if p.mode == 5u {
        let lin = rec2020_to_prophoto(rec);
        encoded = vec3<f32>(
            srgb_encode(max(lin.r, 0.0)),
            srgb_encode(max(lin.g, 0.0)),
            srgb_encode(max(lin.b, 0.0)),
        );
    }
    let base = p.f32_offset + idx * 3u;
    out_f32[base] = encoded.r;
    out_f32[base + 1u] = encoded.g;
    out_f32[base + 2u] = encoded.b;
}

@compute @workgroup_size(16, 16)
fn downsample_rgba(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.dst_height {
        return;
    }
    let k = p.scale_div;
    let x0 = id.x * k;
    let y0 = id.y * k;
    let x1 = min(x0 + k, p.width);
    let y1 = min(y0 + k, p.height);
    var acc = vec4<f32>(0.0);
    for (var y = y0; y < y1; y++) {
        let row = y * p.width;
        for (var x = x0; x < x1; x++) {
            acc += in_rgba[row + x];
        }
    }
    let count = f32((x1 - x0) * (y1 - y0));
    out_rgba[id.y * p.dst_width + id.x] = acc / count;
}

@compute @workgroup_size(16, 16)
fn downsample_rgba_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.height {
        return;
    }
    let k = p.scale_div;
    let x0 = id.x * k;
    let x1 = min(x0 + k, p.width);
    let row = id.y * p.width;
    var acc = vec4<f32>(0.0);
    for (var x = x0; x < x1; x++) {
        acc += in_rgba[row + x];
    }
    out_rgba[id.y * p.dst_width + id.x] = acc / f32(x1 - x0);
}

@compute @workgroup_size(16, 16)
fn downsample_rgba_v(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.dst_height {
        return;
    }
    let k = p.scale_div;
    let y0 = id.y * k;
    let y1 = min(y0 + k, p.height);
    var acc = vec4<f32>(0.0);
    for (var y = y0; y < y1; y++) {
        acc += in_rgba[y * p.width + id.x];
    }
    out_rgba[id.y * p.dst_width + id.x] = acc / f32(y1 - y0);
}

@compute @workgroup_size(16, 16)
fn upsample_rgba(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.dst_height {
        return;
    }
    let inv_k = 1.0 / f32(p.scale_div);
    let max_x = i32(p.width) - 1;
    let max_y = i32(p.height) - 1;
    let fx = (f32(id.x) + 0.5) * inv_k - 0.5;
    let fy = (f32(id.y) + 0.5) * inv_k - 0.5;
    let x0 = clamp(i32(floor(fx)), 0, max_x);
    let y0 = clamp(i32(floor(fy)), 0, max_y);
    let x1 = clamp(x0 + 1, 0, max_x);
    let y1 = clamp(y0 + 1, 0, max_y);
    let tx = clamp(fx - f32(x0), 0.0, 1.0);
    let ty = clamp(fy - f32(y0), 0.0, 1.0);
    let r0 = u32(y0) * p.width;
    let r1 = u32(y1) * p.width;
    let c00 = in_rgba[r0 + u32(x0)];
    let c10 = in_rgba[r0 + u32(x1)];
    let c01 = in_rgba[r1 + u32(x0)];
    let c11 = in_rgba[r1 + u32(x1)];
    let top = c00 + (c10 - c00) * tx;
    let bot = c01 + (c11 - c01) * tx;
    out_rgba[id.y * p.dst_width + id.x] = top + (bot - top) * ty;
}

fn read_interleaved_mask_u8(pixel_idx: u32) -> f32 {
    let byte_idx = pixel_idx * p.mask_groups + p.mask_slot;
    let word = in_u32[byte_idx >> 2u];
    let shift = (byte_idx & 3u) * 8u;
    return f32((word >> shift) & 0xffu) * (1.0 / 255.0);
}

@compute @workgroup_size(16, 16)
fn extract_mask(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.dst_height {
        return;
    }
    let k = p.scale_div;
    let x0 = id.x * k;
    let y0 = id.y * k;
    let x1 = min(x0 + k, p.width);
    let y1 = min(y0 + k, p.height);
    var sum = 0.0;
    for (var y = y0; y < y1; y++) {
        let row = y * p.width;
        for (var x = x0; x < x1; x++) {
            sum += read_interleaved_mask_u8(row + x);
        }
    }
    let avg = sum / f32((x1 - x0) * (y1 - y0));
    out_u32[id.y * p.dst_width + id.x] = bitcast<u32>(avg);
}

@compute @workgroup_size(16, 16)
fn extract_mask_h(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.height {
        return;
    }
    let k = p.scale_div;
    let x0 = id.x * k;
    let x1 = min(x0 + k, p.width);
    let row = id.y * p.width;
    var sum = 0.0;
    for (var x = x0; x < x1; x++) {
        sum += read_interleaved_mask_u8(row + x);
    }
    out_u32[id.y * p.dst_width + id.x] = bitcast<u32>(sum / f32(x1 - x0));
}

@compute @workgroup_size(16, 16)
fn downsample_mask_v(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.dst_width || id.y >= p.dst_height {
        return;
    }
    let k = p.scale_div;
    let y0 = id.y * k;
    let y1 = min(y0 + k, p.height);
    var sum = 0.0;
    for (var y = y0; y < y1; y++) {
        sum += bitcast<f32>(in_u32[y * p.width + id.x]);
    }
    out_u32[id.y * p.dst_width + id.x] = bitcast<u32>(sum / f32(y1 - y0));
}

@compute @workgroup_size(16, 16)
fn mask_auto_blend(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height {
        return;
    }
    let idx = id.y * p.width + id.x;
    let src = in_rgba[idx];
    let dst = in_rgba2[idx];
    var m = 1.0;
    if p.packed_u8_mask != 0u {
        let word = in_u32[idx >> 2u];
        let shift = (idx & 3u) * 8u;
        m = f32((word >> shift) & 0xffu) * (1.0 / 255.0);
    } else {
        m = bitcast<f32>(in_u32[idx]);
    }
    let t = clamp(m * min(p.mask_amount, 1.0), 0.0, 1.0);
    out_rgba[idx] = vec4<f32>(mix(src.rgb, dst.rgb, t), 1.0);
}
