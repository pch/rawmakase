// Preview finishing after the develop stage, on the developed pixels still on the
// device: sharpening, then vignettes and grain, the clipping overlay, the monitor
// profile and 8-bit encoding into the texture the viewport draws, or a threshold view
// in its place. Ports of `quality::sharpen_with_radius`,
// `effects::spatial_finish_scaled`, `Rendered::rgb8`, `Rendered::histogram` and
// `threshold::view`; the CPU versions are the reference.
struct Params {
    // Developed buffer size, and the rectangle of it that is shown.
    width: u32, height: u32, crop_x: u32, crop_y: u32,
    crop_w: u32, crop_h: u32, radius: u32, sharpen: u32,
    amount: f32, threshold: f32, clipping: u32, lut_size: u32,
    // Output pixel of the buffer's first pixel, and the whole output's size.
    origin_x: u32, origin_y: u32, full_w: u32, full_h: u32,
    // `effects::GrainField`.
    scale: f32, grain: f32, grain_cell: f32, grain_coarse: f32,
    // `effects::PostCropVignette`; a zero amount has no vignette.
    grain_seed: u32, vignette: f32, vignette_style: u32, vignette_highlights: f32,
    vignette_scale_x: f32, vignette_scale_y: f32, vignette_power: f32, vignette_midpoint: f32,
    vignette_feather: f32, effects: u32, count: u32, halo: f32,
    // `output_space`: 0 sRGB, or 2 ProPhoto for a threshold view in place of the
    // photo (`view` 1 for the highlights', 2 for the shadows'), as `OutputSpace` codes.
    dark: f32, grain_fine: f32, output_space: u32, view: u32,
    // `ClipSide::romm_cutoff` of the view's side: its channels are judged against it.
    view_cutoff: f32, write_plain: u32, pad6: u32, pad7: u32,
    // 1 when `judged` holds the photo's ProPhoto render, finished as `pixels` is, which
    // the histogram and the clipping overlay judge in Melissa RGB (`rendered::Judged`).
    // `ClipSide::romm_cutoff` of the highlights and the shadows, which the clipped
    // counts and the overlay judge ROMM values against.
    judge: u32, high_cutoff: f32, low_cutoff: f32, pad8: u32,
};
@group(0) @binding(0) var<storage, read_write> pixels: array<f32>;
@group(0) @binding(1) var<storage, read_write> scratch: array<f32>;
@group(0) @binding(2) var<storage, read> weights: array<f32>;
@group(0) @binding(3) var<uniform> p: Params;
@group(0) @binding(4) var lut_tex: texture_3d<f32>;
@group(0) @binding(5) var<storage, read_write> histogram: array<atomic<u32>>;
@group(0) @binding(6) var shown: texture_storage_2d<rgba8unorm, write>;
// The developed samples' positions, as `develop.wgsl` reads them: below `OUTSIDE`
// where there is no photo.
@group(0) @binding(7) var<storage, read> positions: array<f32>;
@group(0) @binding(8) var<storage, read> judged: array<f32>;
@group(0) @binding(9) var plain_out: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(10) var lut_sampler: sampler;
const OUTSIDE: f32 = -1e38;
// The `OutputSpace` code of ProPhoto, in which a judged render is encoded.
const PROPHOTO: u32 = 2u;
const ROMM_LINEAR: f32 = 1.0 / 512.0;
const ROMM_ENCODED: f32 = 1.0 / 32.0;

fn rgb(i: u32) -> vec3<f32> {
    return vec3(pixels[3u * i], pixels[3u * i + 1u], pixels[3u * i + 2u]);
}
// `OutputSpace::luminance` in `space`: Rec. 709 for sRGB, the Y row of ProPhoto
// RGB-to-XYZ.
fn luminance(v: vec3<f32>, space: u32) -> f32 {
    if space == PROPHOTO {
        return 0.28807113 * v.r + 0.7118432 * v.g + 0.000085654 * v.b;
    }
    return 0.2126 * v.r + 0.7152 * v.g + 0.0722 * v.b;
}
const TILE_MAX_RADIUS: u32 = 12u;
const TILE_SPAN: u32 = 16u + 2u * TILE_MAX_RADIUS;
var<workgroup> blur_tile: array<f32, 640>;

fn blur_horizontal_plane(
    group: vec3<u32>,
    lid: vec3<u32>,
    id: vec3<u32>,
    pix_offset: u32,
    scratch_offset: u32,
    space: u32,
) {
    let r = p.radius;
    if r <= TILE_MAX_RADIUS {
        let tile_w = 16u + 2u * r;
        let base_x = i32(group.x * 16u) - i32(r);
        if id.y < p.height {
            let row = pix_offset + id.y * p.width;
            for (var tx = lid.x; tx < tile_w; tx += 16u) {
                let sx = u32(clamp(base_x + i32(tx), 0, i32(p.width) - 1));
                blur_tile[lid.y * TILE_SPAN + tx] = luminance(rgb(row + sx), space);
            }
        }
        workgroupBarrier();
        if id.x < p.width && id.y < p.height {
            var value = 0.0;
            let row_base = lid.y * TILE_SPAN + lid.x;
            for (var k = 0u; k <= 2u * r; k++) {
                value += blur_tile[row_base + k] * weights[k];
            }
            scratch[scratch_offset + id.y * p.width + id.x] = value;
        }
        workgroupBarrier();
    } else if id.x < p.width && id.y < p.height {
        var value = 0.0;
        let row = pix_offset + id.y * p.width;
        for (var k = 0u; k <= 2u * r; k++) {
            let x = u32(clamp(i32(id.x) + i32(k) - i32(r), 0, i32(p.width) - 1));
            value += luminance(rgb(row + x), space) * weights[k];
        }
        scratch[scratch_offset + id.y * p.width + id.x] = value;
    }
}

@compute @workgroup_size(16, 16)
fn blur_horizontal(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(global_invocation_id) id: vec3<u32>,
) {
    blur_horizontal_plane(group, lid, id, 0u, 0u, p.output_space);
    if p.judge == 2u {
        let n = p.width * p.height;
        blur_horizontal_plane(group, lid, id, n, n, PROPHOTO);
    }
}
// `sharpening::Sharpener::delta` for a non-negative `amount` (strength already
// applied): the high-pass shaped, dark halos at `dark` of light ones.
fn sharpen_delta(d: f32, amount: f32, threshold: f32, halo: f32, dark: f32) -> f32 {
    var mask = 1.0;
    if threshold != 0.0 { mask = clamp(abs(d) / threshold, 0.0, 1.0); }
    let k = amount * mask;
    let r = abs(d) / halo;
    let shaped = d / (1.0 + r * r * r);
    return k * select(shaped, shaped * dark, shaped < 0.0);
}

fn sharpen_plane(
    group: vec3<u32>,
    lid: vec3<u32>,
    id: vec3<u32>,
    pix_offset: u32,
    scratch_offset: u32,
    space: u32,
) {
    let r = p.radius;
    var blur = 0.0;
    if r <= TILE_MAX_RADIUS {
        let tile_h = 16u + 2u * r;
        let base_y = i32(group.y * 16u) - i32(r);
        if id.x < p.width {
            for (var ty = lid.y; ty < tile_h; ty += 16u) {
                let sy = u32(clamp(base_y + i32(ty), 0, i32(p.height) - 1));
                blur_tile[ty * 16u + lid.x] = scratch[scratch_offset + sy * p.width + id.x];
            }
        }
        workgroupBarrier();
        if id.x < p.width && id.y < p.height {
            for (var k = 0u; k <= 2u * r; k++) {
                blur += blur_tile[(lid.y + k) * 16u + lid.x] * weights[k];
            }
        }
        workgroupBarrier();
    } else if id.x < p.width && id.y < p.height {
        for (var k = 0u; k <= 2u * r; k++) {
            let y = u32(clamp(i32(id.y) + i32(k) - i32(r), 0, i32(p.height) - 1));
            blur += scratch[scratch_offset + y * p.width + id.x] * weights[k];
        }
    }
    if id.x < p.width && id.y < p.height {
        let i = pix_offset + id.y * p.width + id.x;
        let color = rgb(i);
        let d = luminance(color, space) - blur;
        let delta = sharpen_delta(d, p.amount, p.threshold, p.halo, p.dark);
        let result = clamp(color + vec3(delta), vec3(0.0), vec3(1.0));
        pixels[3u * i] = result.r;
        pixels[3u * i + 1u] = result.g;
        pixels[3u * i + 2u] = result.b;
    }
}

@compute @workgroup_size(16, 16)
fn sharpen(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(global_invocation_id) id: vec3<u32>,
) {
    sharpen_plane(group, lid, id, 0u, 0u, p.output_space);
    if p.judge == 2u {
        let n = p.width * p.height;
        sharpen_plane(group, lid, id, n, n, PROPHOTO);
    }
}

// `grain::hash`: integer hash to [-1, 1].
fn hash(x: i32, y: i32, seed: u32) -> f32 {
    var v = (bitcast<u32>(x) * 0x9e3779b9u) ^ (bitcast<u32>(y) * 0x85ebca6bu) ^ seed;
    v ^= v >> 16u;
    v *= 0x7feb352du;
    v ^= v >> 15u;
    v *= 0x846ca68bu;
    v ^= v >> 16u;
    return f32(v) / 4294967295.0 * 2.0 - 1.0;
}
fn grain_noise(x: f32, y: f32, size: f32, seed: u32) -> f32 {
    let sx = x / size;
    let sy = y / size;
    let ix = i32(floor(sx));
    let iy = i32(floor(sy));
    let fa = sx - f32(ix);
    let fb = sy - f32(iy);
    let a = fa * fa * (3.0 - 2.0 * fa);
    let b = fb * fb * (3.0 - 2.0 * fb);
    let n = hash(ix, iy, seed) * (1.0 - a) + hash(ix + 1, iy, seed) * a;
    let m = hash(ix, iy + 1, seed) * (1.0 - a) + hash(ix + 1, iy + 1, seed) * a;
    return n * (1.0 - b) + m * b;
}
// `grain::GrainField::strength`: by encoded luminance.
const GRAIN_L = array<f32, 9>(0.0, 0.023, 0.156, 0.41, 0.62, 0.8, 0.91, 0.964, 1.0);
const GRAIN_GAIN = array<f32, 9>(0.0, 0.5, 1.14, 1.08, 1.0, 0.94, 0.86, 0.61, 0.3);
fn grain_strength(l: f32) -> f32 {
    var i = 1u;
    while i < 8u && GRAIN_L[i] <= l {
        i++;
    }
    let t = clamp((l - GRAIN_L[i - 1u]) / (GRAIN_L[i] - GRAIN_L[i - 1u]), 0.0, 1.0);
    return GRAIN_GAIN[i - 1u] + (GRAIN_GAIN[i] - GRAIN_GAIN[i - 1u]) * t;
}
// Rust's `round`: halves away from zero (WGSL's `round` goes to even).
fn round_away(v: f32) -> f32 {
    return sign(v) * floor(abs(v) + 0.5);
}
// `pow` for a non-negative base, which WGSL leaves undefined at zero.
fn power(base: f32, exponent: f32) -> f32 {
    if base <= 0.0 { return 0.0; }
    return pow(base, exponent);
}
// `rawmakase_model::color::srgb_decode` and `srgb_encode`.
fn decode(v: f32) -> f32 {
    if v <= 0.04045 { return v / 12.92; }
    return pow((v + 0.055) / 1.055, 2.4);
}
fn encode(v: f32) -> f32 {
    if v <= 0.0031308 { return 12.92 * v; }
    return 1.055 * power(v, 1.0 / 2.4) - 0.055;
}
// `OutputSpace::decode` and `OutputSpace::encode` of `space`.
fn decode_space(v: f32, space: u32) -> f32 {
    if space == PROPHOTO {
        if v < ROMM_ENCODED { return v / 16.0; }
        return power(v, 1.8);
    }
    return decode(v);
}
fn encode_space(v: f32, space: u32) -> f32 {
    if space == PROPHOTO {
        if v < ROMM_LINEAR { return 16.0 * v; }
        return power(v, 1.0 / 1.8);
    }
    return encode(v);
}
// `color::melissa`: a ROMM-encoded channel in Melissa RGB, ProPhoto's primaries with
// the sRGB curve. Above `0.0031308^(1/1.8) ≈ 0.040616024`, `(v^1.8)^(1/2.4) = v^(3/4)
// = sqrt(v) * sqrt(sqrt(v))`, avoiding two `pow()` calls per channel.
const MELISSA_KNEE: f32 = 0.040616024;
fn melissa_ch(v: f32) -> f32 {
    if v >= MELISSA_KNEE {
        let s = sqrt(v);
        return 1.055 * (s * sqrt(s)) - 0.055;
    }
    if v < ROMM_ENCODED {
        return 0.8075 * v;
    }
    return 12.92 * pow(v, 1.8);
}
fn melissa(romm: vec3<f32>) -> vec3<f32> {
    return vec3(melissa_ch(romm.r), melissa_ch(romm.g), melissa_ch(romm.b));
}
// `threshold::view` of a ROMM-encoded color, judged in Melissa RGB against `cutoff`,
// `ClipSide::romm_cutoff`: the highlights' view lights each channel at or above it on
// black, the shadows' takes each one at or below it out of white. A pixel `outside`
// the photo shows unclipped.
fn threshold_view(romm: vec3<f32>, side: u32, cutoff: f32, outside: bool) -> vec3<f32> {
    if side == 1u {
        return select(vec3(0.0), select(vec3(0.0), vec3(1.0), romm >= vec3(cutoff)), !outside);
    }
    return select(select(vec3(1.0), vec3(0.0), romm <= vec3(cutoff)), vec3(1.0), outside);
}
// `vignette::tone` and `tone_ev`: Camera Raw's neutral tone response and its inverse.
fn tone(ev: f32) -> f32 {
    let last = 24u;
    let at = (ev - TONE_START_EV) / TONE_STEP_EV;
    var log2v = 0.0;
    if at <= 0.0 {
        log2v = TONE_LOG2[0] + ev - TONE_START_EV;
    } else if at < f32(last) {
        let i = u32(at);
        log2v = TONE_LOG2[i] + (TONE_LOG2[i + 1u] - TONE_LOG2[i]) * (at - f32(i));
    }
    return exp2(log2v);
}
fn tone_ev(y: f32) -> f32 {
    let log2v = log2(y);
    let last = 24u;
    if log2v <= TONE_LOG2[0] { return TONE_START_EV + log2v - TONE_LOG2[0]; }
    if log2v >= TONE_LOG2[last] { return TONE_START_EV + f32(last) * TONE_STEP_EV; }
    var lo = 0u;
    var hi = last;
    while hi - lo > 1u {
        let mid = (lo + hi) / 2u;
        if TONE_LOG2[mid] <= log2v { lo = mid; } else { hi = mid; }
    }
    let t = (log2v - TONE_LOG2[lo]) / (TONE_LOG2[hi] - TONE_LOG2[lo]);
    return TONE_START_EV + (f32(lo) + t) * TONE_STEP_EV;
}
// `PostCropVignette::mask`.
fn vignette_mask(nx: f32, ny: f32) -> f32 {
    let q = clamp(
        (power(abs(nx * p.vignette_scale_x), p.vignette_power)
            + power(abs(ny * p.vignette_scale_y), p.vignette_power)) / 2.0,
        1e-6,
        1.0 - 1e-6,
    );
    let z = clamp((log(q / (1.0 - q)) - p.vignette_midpoint) / p.vignette_feather, -40.0, 40.0);
    return 1.0 / (1.0 + exp(-z));
}
fn paint_darken(b: vec3<f32>, amount: f32, mask: f32) -> vec3<f32> {
    return b * (1.0 - (1.0 - decode(1.0 - amount)) * (1.0 - decode(1.0 - mask)));
}
// `PostCropVignette::apply`; styles use Lightroom's codes: 1 Highlight Priority,
// 2 Color Priority, 3 Paint Overlay.
fn vignette(encoded: vec3<f32>, mask: f32, space: u32) -> vec3<f32> {
    let e = clamp(encoded, vec3(0.0), vec3(1.0));
    // The sliders and the mask are in the sRGB curve in every space, as in `vignette.rs`.
    let b = vec3(decode_space(e.r, space), decode_space(e.g, space), decode_space(e.b, space));
    let x = abs(p.vignette);
    var out = b;
    if p.vignette_style == 3u {
        if p.vignette < 0.0 {
            out = paint_darken(b, x, mask);
        } else {
            out = b + (vec3(1.0) - b) * (decode(x) * decode(mask));
        }
    } else if p.vignette > 0.0 {
        var strength = 1.1;
        if p.vignette_style == 2u { strength = 0.61; }
        let opacity = strength * decode(x) * decode(mask);
        let white = exp2(SCENE_WHITE_EV);
        for (var c = 0u; c < 3u; c++) {
            let scene = exp2(tone_ev(max(b[c], 1e-12)));
            out[c] = tone(log2(scene + (white - scene) * opacity));
        }
    } else {
        let shape = 1.7625 + 0.6875 * x * x;
        let gain = 1.0 - 0.97 * (1.0 - decode(1.0 - x)) * (1.0 - power(1.0 - mask, shape));
        let y = luminance(b, space);
        var protect = 1.0;
        if p.vignette_highlights > 0.0 {
            protect = power(1.0 - smoothstep(0.198, 1.108, y), pow(p.vignette_highlights, 1.43));
        }
        let ev = log2(gain) * protect;
        for (var c = 0u; c < 3u; c++) {
            if b[c] > 0.0 { out[c] = tone(tone_ev(b[c]) + ev); } else { out[c] = 0.0; }
        }
        if p.vignette_style == 2u {
            let painted = paint_darken(b, x, mask);
            let w = 0.13 + 0.19 * x;
            for (var c = 0u; c < 3u; c++) {
                out[c] = power(out[c], 1.0 - w) * power(painted[c], w);
            }
        }
    }
    let o = clamp(out, vec3(0.0), vec3(1.0));
    return vec3(encode_space(o.r, space), encode_space(o.g, space), encode_space(o.b, space));
}
// Position-dependent vignette mask and raw grain noise shared between `color` and
// `romm` at output pixel `(x, y)`.
struct SpatialSample {
    vmask: f32,
    grain_raw: f32,
}
fn spatial_sample(x: u32, y: u32) -> SpatialSample {
    var vmask = 0.0;
    if p.vignette != 0.0 {
        let nx = ((f32(x) + 0.5) / f32(p.full_w) - 0.5) * 2.0;
        let ny = ((f32(y) + 0.5) / f32(p.full_h) - 0.5) * 2.0;
        vmask = vignette_mask(nx, ny);
    }
    var grain_raw = 0.0;
    if p.grain != 0.0 {
        var gx = f32(x);
        var gy = f32(y);
        if p.scale != 1.0 {
            gx = (f32(x) + 0.5) / p.scale - 0.5;
            gy = (f32(y) + 0.5) / p.scale - 0.5;
        }
        // Grain below a pixel wide averages away within the pixel.
        let averaged = min(p.grain_cell * p.scale, 1.0);
        let coarse = grain_noise(gx, gy, p.grain_cell, p.grain_seed) * averaged;
        let fine = hash(i32(round_away(gx)), i32(round_away(gy)), p.grain_seed ^ 0x21f09u)
            * min(p.scale, 1.0);
        grain_raw = (coarse * p.grain_coarse + fine * p.grain_fine) * p.grain;
    }
    return SpatialSample(vmask, grain_raw);
}
// Post-Crop Vignette and Film Grain of `color`, encoded in `space`, reusing `s`.
fn spatial_apply(color: vec3<f32>, s: SpatialSample, space: u32) -> vec3<f32> {
    var c = color;
    let l = luminance(c, space);
    if p.vignette != 0.0 {
        c = vignette(c, s.vmask, space);
    }
    var noise = 0.0;
    if p.grain != 0.0 {
        noise = s.grain_raw * grain_strength(l);
    }
    return clamp(c + vec3(noise), vec3(0.0), vec3(1.0));
}
// The monitor profile as a 3D Rgba8Unorm lattice over 8-bit input, `lut_size`
// points per axis at equal byte steps (blue along X, green along Y, red along Z),
// interpolated trilinearly by the texture unit.
fn monitor(bytes: vec3<f32>) -> vec3<f32> {
    let n = f32(p.lut_size);
    let uvw = (vec3(bytes.b, bytes.g, bytes.r) / 255.0 * (n - 1.0) + 0.5) / n;
    return floor(textureSampleLevel(lut_tex, lut_sampler, uvw, 0.0).rgb * 255.0 + 0.5);
}
// The histogram's bins as this workgroup counts them: per channel 256 levels, then
// the clipped highlights and shadows (`Histogram`), added to `histogram` once per
// workgroup rather than per pixel, which on integrated GPUs serialised on the global
// atomics. Each workgroup finishes a 64 × 64 tile, each invocation a 4 × 4 lattice of
// it (neighbouring invocations on neighbouring pixels), so few tiles add their counts.
const BINS: u32 = 774u;
const TILE: u32 = 64u;
var<workgroup> counts: array<atomic<u32>, 774>;
// Adds `romm`, a ROMM-encoded color before the monitor profile, to this workgroup's
// bins of Melissa RGB, as `rendered::Judged` counts it.
fn count(romm: vec3<f32>) {
    // The sRGB curve leaves white a float short of 1 (1.055 - 0.055), which would bin
    // it at 254; `Judged` bins it at 255, as its exact value is.
    let bins = vec3<u32>(min(melissa(romm) * 255.0 + 1e-3, vec3(255.0)));
    atomicAdd(&counts[bins.r], 1u);
    atomicAdd(&counts[256u + bins.g], 1u);
    atomicAdd(&counts[512u + bins.b], 1u);
    // `Clipped`: per channel, highlights then shadows.
    for (var c = 0u; c < 3u; c++) {
        if romm[c] >= p.high_cutoff { atomicAdd(&counts[768u + c], 1u); }
        if romm[c] <= p.low_cutoff { atomicAdd(&counts[771u + c], 1u); }
    }
}
// Whether the developed pixel `i` shows the photo: a transformed photo leaves none in
// its corners, which Lightroom leaves out of its histogram, warnings and view.
fn inside(i: u32) -> bool {
    return positions[2u * i] > OUTSIDE;
}
// Vertical Gaussian blur + unsharp mask applied in registers when `p.sharpen == 2u`,
// avoiding a separate `sharpen` pass that writes and re-reads the full `pixels` buffer.
fn sharpen_vertical(
    bx: u32,
    by: u32,
    color: vec3<f32>,
    scratch_offset: u32,
    space: u32,
) -> vec3<f32> {
    let r = p.radius;
    var vblur = 0.0;
    for (var k = 0u; k <= 2u * r; k++) {
        let sy = u32(clamp(i32(by) + i32(k) - i32(r), 0, i32(p.height) - 1));
        vblur += scratch[scratch_offset + sy * p.width + bx] * weights[k];
    }
    let d = luminance(color, space) - vblur;
    let delta = sharpen_delta(d, p.amount, p.threshold, p.halo, p.dark);
    return clamp(color + vec3(delta), vec3(0.0), vec3(1.0));
}
fn finish_pixel(x: u32, y: u32, counting: bool) {
    let bx = p.crop_x + x;
    let by = p.crop_y + y;
    let i = by * p.width + bx;
    let photo = inside(i);
    var color = rgb(i);
    if p.sharpen == 2u {
        color = sharpen_vertical(bx, by, color, 0u, p.output_space);
    }
    var sp = SpatialSample(0.0, 0.0);
    if p.effects != 0u {
        sp = spatial_sample(p.origin_x + bx, p.origin_y + by);
        color = spatial_apply(color, sp, p.output_space);
    }
    // The photo in ProPhoto, judged in Melissa RGB: a threshold view's own pixels, or
    // the photo's ProPhoto render beside its sRGB one, finished alike.
    var romm = vec3(0.0);
    if p.view != 0u {
        romm = clamp(color, vec3(0.0), vec3(1.0));
    } else if p.judge != 0u {
        if p.judge == 2u {
            let n = p.width * p.height;
            romm = rgb(n + i);
            if p.sharpen == 2u {
                romm = sharpen_vertical(bx, by, romm, n, PROPHOTO);
            }
        } else {
            romm = vec3(judged[3u * i], judged[3u * i + 1u], judged[3u * i + 2u]);
        }
        if p.effects != 0u {
            romm = spatial_apply(romm, sp, PROPHOTO);
        }
        romm = clamp(romm, vec3(0.0), vec3(1.0));
    }
    if counting && photo {
        count(romm);
    }
    // A threshold view replaces the photo, without the overlay or monitor profile.
    if p.view != 0u {
        textureStore(shown, vec2(x, y), vec4(threshold_view(romm, p.view, p.view_cutoff, !photo), 1.0));
        return;
    }
    var bytes = floor(clamp(color, vec3(0.0), vec3(1.0)) * 255.0 + 0.5);
    if p.write_plain != 0u {
        textureStore(plain_out, vec2(x, y), vec4(bytes / 255.0, 1.0));
    }
    if p.lut_size > 1u {
        bytes = monitor(bytes);
    }
    // `ClipOverlay`: 1 highlights, 2 shadows, judged in Melissa RGB.
    if (p.clipping & 1u) != 0u && photo && any(romm >= vec3(p.high_cutoff)) {
        bytes = vec3(255.0, 40.0, 40.0);
    } else if (p.clipping & 2u) != 0u && photo && all(romm <= vec3(p.low_cutoff)) {
        bytes = vec3(40.0, 80.0, 255.0);
    }
    textureStore(shown, vec2(x, y), vec4(bytes / 255.0, 1.0));
}
@compute @workgroup_size(16, 16)
fn spatial_only(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height { return; }
    let i = id.y * p.width + id.x;
    let sp = spatial_sample(p.origin_x + id.x, p.origin_y + id.y);
    let c = spatial_apply(rgb(i), sp, p.output_space);
    pixels[3u * i] = c.r;
    pixels[3u * i + 1u] = c.g;
    pixels[3u * i + 2u] = c.b;
    if p.judge == 2u {
        let j = p.width * p.height + i;
        let r = spatial_apply(rgb(j), sp, PROPHOTO);
        pixels[3u * j] = r.r;
        pixels[3u * j + 1u] = r.g;
        pixels[3u * j + 2u] = r.b;
    }
}
@compute @workgroup_size(16, 16)
fn judge_only(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    for (var b = local; b < BINS; b += 256u) {
        atomicStore(&counts[b], 0u);
    }
    workgroupBarrier();
    for (var dy = 0u; dy < 4u; dy++) {
        for (var dx = 0u; dx < 4u; dx++) {
            let x = group.x * TILE + lid.x + 16u * dx;
            let y = group.y * TILE + lid.y + 16u * dy;
            if x < p.crop_w && y < p.crop_h {
                let bx = p.crop_x + x;
                let by = p.crop_y + y;
                let i = by * p.width + bx;
                if inside(i) {
                    var romm = rgb(i);
                    if p.sharpen == 2u {
                        romm = sharpen_vertical(bx, by, romm, 0u, PROPHOTO);
                    }
                    if p.effects != 0u {
                        let sp = spatial_sample(p.origin_x + bx, p.origin_y + by);
                        romm = spatial_apply(romm, sp, PROPHOTO);
                    }
                    count(clamp(romm, vec3(0.0), vec3(1.0)));
                }
            }
        }
    }
    workgroupBarrier();
    for (var b = local; b < BINS; b += 256u) {
        let n = atomicLoad(&counts[b]);
        if n != 0u {
            atomicAdd(&histogram[b], n);
        }
    }
}
@compute @workgroup_size(16, 16)
fn present(
    @builtin(workgroup_id) group: vec3<u32>,
    @builtin(local_invocation_id) lid: vec3<u32>,
    @builtin(local_invocation_index) local: u32,
) {
    let counting = p.count != 0u;
    if counting {
        for (var b = local; b < BINS; b += 256u) {
            atomicStore(&counts[b], 0u);
        }
    }
    workgroupBarrier();
    // Every invocation reaches the barriers; pixels outside the crop are skipped.
    for (var dy = 0u; dy < 4u; dy++) {
        for (var dx = 0u; dx < 4u; dx++) {
            let x = group.x * TILE + lid.x + 16u * dx;
            let y = group.y * TILE + lid.y + 16u * dy;
            if x < p.crop_w && y < p.crop_h {
                finish_pixel(x, y, counting);
            }
        }
    }
    workgroupBarrier();
    if counting {
        for (var b = local; b < BINS; b += 256u) {
            let n = atomicLoad(&counts[b]);
            if n != 0u {
                atomicAdd(&histogram[b], n);
            }
        }
    }
}
