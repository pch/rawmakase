// Batched local Laplacian filter compute kernels matching
// `local_tone::laplacian_filter` (both `laplacian_base` with `sym = 0` and
// `laplacian_base_sym` with `sym = 1`).
//
// All reference levels `j = 0..count` are remapped and downsampled in 3D
// workgroups `(x, y, j)`. During bottom-up collapse, each output pixel at
// pyramid level `l` reads only the at-most-two reference levels bracketing
// `gauss[l][x, y]` and evaluates their separable upsampling in registers,
// avoiding full-pyramid upsampling and multi-slice reduction buffers.

struct Params {
    src_w: u32,
    src_h: u32,
    dst_w: u32,
    dst_h: u32,
    src_off: u32,
    dst_off: u32,
    src_stride: u32,
    dst_stride: u32,
    aux_off: u32,
    count: u32,
    sym: u32,
    pad0: u32,
    first: f32,
    step: f32,
    inv_step: f32,
    neg_half_inv_sigma2: f32,
}

@group(0) @binding(0) var<storage, read> buf0: array<f32>;
@group(0) @binding(1) var<storage, read> buf1: array<f32>;
@group(0) @binding(2) var<storage, read> buf2: array<f32>;
@group(0) @binding(3) var<storage, read_write> buf3: array<f32>;
@group(0) @binding(4) var<uniform> u: Params;

fn mirror(v_in: i32, n_u: u32) -> u32 {
    let n = i32(n_u);
    let v = abs(v_in);
    let r = select(v, 2 * n - 2 - v, v >= n);
    return u32(clamp(r, 0, n - 1));
}

fn clamp_idx(v: i32, n_u: u32) -> u32 {
    return u32(clamp(v, 0, i32(n_u) - 1));
}

// Remap `logs` (`buf0[0..dst_w*dst_h]`) about each reference level `k_j` into
// `buf3[j * dst_stride ..]`.
@compute @workgroup_size(16, 16, 1)
fn remap(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    let j = gid.z;
    if (x >= u.dst_w || y >= u.dst_h || j >= u.count) {
        return;
    }
    let i = y * u.dst_w + x;
    let l = buf0[i];
    let k = u.first + f32(j) * u.step;
    let d = l - k;
    let d2 = d * d;
    let v = select(l, l + exp(d2 * u.neg_half_inv_sigma2) * (k - l), d2 < 81.0);
    buf3[j * u.dst_stride + i] = v;
}

// Horizontal reduce of `count` slices (`src_w x src_h` -> `dst_w x src_h`).
@compute @workgroup_size(16, 16, 1)
fn down_h(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    let j = gid.z;
    if (x >= u.dst_w || y >= u.src_h || j >= u.count) {
        return;
    }
    let row = j * u.src_stride + u.src_off + y * u.src_w;
    var val: f32;
    if (u.sym != 0u && u.src_w == u.dst_w) {
        val = buf0[row + x];
    } else if (u.sym != 0u && (u.src_w & 1u) == 0u) {
        let i = i32(2u * x);
        let s0 = buf0[row + clamp_idx(i - 1, u.src_w)];
        let s1 = buf0[row + u32(i)];
        let s2 = buf0[row + clamp_idx(i + 1, u.src_w)];
        let s3 = buf0[row + clamp_idx(i + 2, u.src_w)];
        val = (s0 + s3) * 0.125 + (s1 + s2) * 0.375;
    } else {
        let i = i32(2u * x);
        let s0 = buf0[row + mirror(i - 2, u.src_w)];
        let s1 = buf0[row + mirror(i - 1, u.src_w)];
        let s2 = buf0[row + mirror(i, u.src_w)];
        let s3 = buf0[row + mirror(i + 1, u.src_w)];
        let s4 = buf0[row + mirror(i + 2, u.src_w)];
        val = (((s0 * 0.0625 + s1 * 0.25) + s2 * 0.375) + s3 * 0.25) + s4 * 0.0625;
    }
    buf3[j * u.dst_stride + u.dst_off + y * u.dst_w + x] = val;
}

// Vertical reduce of `count` slices (`dst_w x src_h` -> `dst_w x dst_h`).
@compute @workgroup_size(16, 16, 1)
fn down_v(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    let j = gid.z;
    if (x >= u.dst_w || y >= u.dst_h || j >= u.count) {
        return;
    }
    let base = j * u.src_stride + u.src_off;
    var val: f32;
    if (u.sym != 0u && u.src_h == u.dst_h) {
        val = buf0[base + y * u.dst_w + x];
    } else if (u.sym != 0u && (u.src_h & 1u) == 0u) {
        let i = i32(2u * y);
        let r0 = buf0[base + clamp_idx(i - 1, u.src_h) * u.dst_w + x];
        let r1 = buf0[base + u32(i) * u.dst_w + x];
        let r2 = buf0[base + clamp_idx(i + 1, u.src_h) * u.dst_w + x];
        let r3 = buf0[base + clamp_idx(i + 2, u.src_h) * u.dst_w + x];
        val = (r0 + r3) * 0.125 + (r1 + r2) * 0.375;
    } else {
        let i = i32(2u * y);
        let r0 = buf0[base + mirror(i - 2, u.src_h) * u.dst_w + x];
        let r1 = buf0[base + mirror(i - 1, u.src_h) * u.dst_w + x];
        let r2 = buf0[base + mirror(i, u.src_h) * u.dst_w + x];
        let r3 = buf0[base + mirror(i + 1, u.src_h) * u.dst_w + x];
        let r4 = buf0[base + mirror(i + 2, u.src_h) * u.dst_w + x];
        val = (((r0 * 0.0625 + r1 * 0.25) + r2 * 0.375) + r3 * 0.25) + r4 * 0.0625;
    }
    buf3[j * u.dst_stride + u.dst_off + y * u.dst_w + x] = val;
}

fn up_row_b1(row: u32, x: u32) -> f32 {
    if (u.sym != 0u && u.dst_w == u.src_w) {
        return buf1[row + x];
    }
    let c = i32(x / 2u);
    if (u.sym != 0u && (u.dst_w & 1u) == 0u && u.src_w == u.dst_w / 2u) {
        if ((x & 1u) == 0u) {
            return buf1[row + clamp_idx(c - 1, u.src_w)] * 0.25 + buf1[row + u32(c)] * 0.75;
        }
        return buf1[row + u32(c)] * 0.75 + buf1[row + clamp_idx(c + 1, u.src_w)] * 0.25;
    }
    if ((x & 1u) == 0u) {
        return buf1[row + mirror(c - 1, u.src_w)] * 0.125
            + buf1[row + mirror(c, u.src_w)] * 0.75
            + buf1[row + mirror(c + 1, u.src_w)] * 0.125;
    }
    return (buf1[row + mirror(c, u.src_w)] + buf1[row + mirror(c + 1, u.src_w)]) * 0.5;
}

fn up_sample_b1(base: u32, x: u32, y: u32) -> f32 {
    if (u.sym != 0u && u.dst_h == u.src_h) {
        return up_row_b1(base + y * u.src_w, x);
    }
    let c = i32(y / 2u);
    if (u.sym != 0u && (u.dst_h & 1u) == 0u && u.src_h == u.dst_h / 2u) {
        if ((y & 1u) == 0u) {
            let a = up_row_b1(base + clamp_idx(c - 1, u.src_h) * u.src_w, x);
            let b = up_row_b1(base + u32(c) * u.src_w, x);
            return a * 0.25 + b * 0.75;
        }
        let a = up_row_b1(base + u32(c) * u.src_w, x);
        let b = up_row_b1(base + clamp_idx(c + 1, u.src_h) * u.src_w, x);
        return a * 0.75 + b * 0.25;
    }
    if ((y & 1u) == 0u) {
        let a = up_row_b1(base + mirror(c - 1, u.src_h) * u.src_w, x);
        let b = up_row_b1(base + mirror(c, u.src_h) * u.src_w, x);
        let d = up_row_b1(base + mirror(c + 1, u.src_h) * u.src_w, x);
        return a * 0.125 + b * 0.75 + d * 0.125;
    }
    let a = up_row_b1(base + mirror(c, u.src_h) * u.src_w, x);
    let b = up_row_b1(base + mirror(c + 1, u.src_h) * u.src_w, x);
    return (a + b) * 0.5;
}

fn up_row_b2(row: u32, x: u32) -> f32 {
    if (u.sym != 0u && u.dst_w == u.src_w) {
        return buf2[row + x];
    }
    let c = i32(x / 2u);
    if (u.sym != 0u && (u.dst_w & 1u) == 0u && u.src_w == u.dst_w / 2u) {
        if ((x & 1u) == 0u) {
            return buf2[row + clamp_idx(c - 1, u.src_w)] * 0.25 + buf2[row + u32(c)] * 0.75;
        }
        return buf2[row + u32(c)] * 0.75 + buf2[row + clamp_idx(c + 1, u.src_w)] * 0.25;
    }
    if ((x & 1u) == 0u) {
        return buf2[row + mirror(c - 1, u.src_w)] * 0.125
            + buf2[row + mirror(c, u.src_w)] * 0.75
            + buf2[row + mirror(c + 1, u.src_w)] * 0.125;
    }
    return (buf2[row + mirror(c, u.src_w)] + buf2[row + mirror(c + 1, u.src_w)]) * 0.5;
}

fn up_sample_b2(base: u32, x: u32, y: u32) -> f32 {
    if (u.sym != 0u && u.dst_h == u.src_h) {
        return up_row_b2(base + y * u.src_w, x);
    }
    let c = i32(y / 2u);
    if (u.sym != 0u && (u.dst_h & 1u) == 0u && u.src_h == u.dst_h / 2u) {
        if ((y & 1u) == 0u) {
            let a = up_row_b2(base + clamp_idx(c - 1, u.src_h) * u.src_w, x);
            let b = up_row_b2(base + u32(c) * u.src_w, x);
            return a * 0.25 + b * 0.75;
        }
        let a = up_row_b2(base + u32(c) * u.src_w, x);
        let b = up_row_b2(base + clamp_idx(c + 1, u.src_h) * u.src_w, x);
        return a * 0.75 + b * 0.25;
    }
    if ((y & 1u) == 0u) {
        let a = up_row_b2(base + mirror(c - 1, u.src_h) * u.src_w, x);
        let b = up_row_b2(base + mirror(c, u.src_h) * u.src_w, x);
        let d = up_row_b2(base + mirror(c + 1, u.src_h) * u.src_w, x);
        return a * 0.125 + b * 0.75 + d * 0.125;
    }
    let a = up_row_b2(base + mirror(c, u.src_h) * u.src_w, x);
    let b = up_row_b2(base + mirror(c + 1, u.src_h) * u.src_w, x);
    return (a + b) * 0.5;
}

// Fused level collapse: `buf3[x, y] = up(cur)[x, y] + detail[l][x, y]`.
// `buf0` = gauss pyramid, `buf1` = remapped pyramid, `buf2` = `cur` (at `aux_off`).
@compute @workgroup_size(16, 16, 1)
fn collapse_level(@builtin(global_invocation_id) gid: vec3<u32>) {
    let x = gid.x;
    let y = gid.y;
    if (x >= u.dst_w || y >= u.dst_h) {
        return;
    }
    let idx = y * u.dst_w + x;
    let cur_up = up_sample_b2(u.aux_off, x, y);
    let g = buf0[u.dst_off + idx];
    let t = (g - u.first) * u.inv_step;
    let j0 = u32(clamp(i32(floor(t)), 0, i32(u.count) - 1));
    let k0 = u.first + f32(j0) * u.step;
    let w0 = 1.0 - abs(g - k0) * u.inv_step;
    var detail = 0.0;
    if (w0 > 0.0) {
        let slice0 = j0 * u.src_stride;
        let fine0 = buf1[slice0 + u.dst_off + idx];
        let up0 = up_sample_b1(slice0 + u.src_off, x, y);
        detail += w0 * (fine0 - up0);
    }
    let j1 = j0 + 1u;
    if (j1 < u.count) {
        let k1 = u.first + f32(j1) * u.step;
        let w1 = 1.0 - abs(g - k1) * u.inv_step;
        if (w1 > 0.0) {
            let slice1 = j1 * u.src_stride;
            let fine1 = buf1[slice1 + u.dst_off + idx];
            let up1 = up_sample_b1(slice1 + u.src_off, x, y);
            detail += w1 * (fine1 - up1);
        }
    }
    buf3[idx] = cur_up + detail;
}
