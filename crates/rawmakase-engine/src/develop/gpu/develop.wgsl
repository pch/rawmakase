// The per-pixel color and tone stage: a port of `pipeline::process_pixel` for recipes
// with a camera profile (see `pixel_params.rs`).
// The CPU implementation is the reference; functions keep its names and order.
// `P_*` indices into `params` are generated from `pixel_params::slot`.

@group(0) @binding(0) var<storage, read> samples: array<f32>;
@group(0) @binding(1) var<storage, read> positions: array<f32>;
@group(0) @binding(2) var<storage, read_write> output: array<f32>;
@group(0) @binding(3) var<storage, read> params: array<f32>;
@group(0) @binding(4) var<storage, read> tables: array<f32>;
@group(0) @binding(5) var<uniform> size: vec4<u32>;
// Mask weights: one byte per mask, four per word, `P_MASK_WORDS` words per pixel.
@group(0) @binding(6) var<storage, read> weights: array<u32>;
// The Shadows/Highlights map's grids (`local_tone::MapGrid`), kept on the device per map.
@group(0) @binding(7) var<storage, read> grid: array<f32>;
// The camera color per sample, kept between renders that change only the stages after
// it: `size.z` 1 reads it, 2 computes and writes it, 0 neither (see `Kept`).
@group(0) @binding(8) var<storage, read_write> kept: array<f32>;

const TO_2020 = mat3x3<f32>(
    vec3(0.627404, 0.069097, 0.016391),
    vec3(0.329283, 0.91954, 0.088013),
    vec3(0.043313, 0.011362, 0.895595),
);
const FROM_2020 = mat3x3<f32>(
    vec3(1.660491, -0.12455, -0.018151),
    vec3(-0.587641, 1.1329, -0.100579),
    vec3(-0.07285, -0.008349, 1.11873),
);
const PRO_TO_RGB = mat3x3<f32>(
    vec3(2.034075, -0.228813, -0.00857),
    vec3(-0.727334, 1.231731, -0.153286),
    vec3(-0.306742, -0.002918, 1.161856),
);
const RGB_TO_PRO = mat3x3<f32>(
    vec3(0.529345, 0.098374, 0.016883),
    vec3(0.330072, 0.873462, 0.117673),
    vec3(0.140583, 0.028164, 0.865444),
);
// `color::output::SRGB_TO_ADOBE` and `SRGB_TO_PROPHOTO` (column-major).
const SRGB_TO_ADOBE = mat3x3<f32>(
    vec3(0.7151256, 0.0, 0.0),
    vec3(0.2848744, 1.0, 0.04116195),
    vec3(0.0, 0.0, 0.95883805),
);
const SRGB_TO_PROPHOTO = mat3x3<f32>(
    vec3(0.5292804, 0.09836622, 0.016875341),
    vec3(0.330153, 0.8734639, 0.11765941),
    vec3(0.14056661, 0.028169824, 0.8654652),
);
const ADOBE_GAMMA: f32 = 563.0 / 256.0;
const ROMM_LINEAR: f32 = 1.0 / 512.0;
const TAU: f32 = 6.28318530717958647692;
const OUTSIDE: f32 = -1e38;

fn p(i: u32) -> f32 {
    return params[i];
}

// masks::local: the pixel's summed mask adjustments, and whether any mask reaches it.
const LOCAL_LEN: u32 = 20u;
const L_TEMPERATURE: u32 = 0u;
const L_TINT: u32 = 1u;
const L_EXPOSURE: u32 = 2u;
const L_CONTRAST: u32 = 3u;
const L_HIGHLIGHTS: u32 = 4u;
const L_SHADOWS: u32 = 5u;
const L_WHITES: u32 = 6u;
const L_BLACKS: u32 = 7u;
const L_DEHAZE: u32 = 10u;
const L_HUE: u32 = 11u;
const L_SATURATION: u32 = 12u;
const L_COLOR: u32 = 15u;
const L_HUE_MAX: u32 = 18u;
var<private> delta: array<f32, 20>;
var<private> masked: bool;
// masks::light: how much of the pixel the masks' own lights take, and their camera
// stage (the rows of camera RGB to linear RGB, and the HueSatMaps' blend), each light
// times its share.
var<private> light_coverage: f32;
var<private> light_camera: array<vec3<f32>, 3>;
var<private> light_hue: f32;
const LIGHT_PARAMS: u32 = 11u;
fn load_lights(i: u32, n: u32, words: u32) {
    light_coverage = 0.0;
    let base = offset(P_MASK_LIGHTS);
    if base < 0 {
        return;
    }
    light_camera = array(vec3(0.0), vec3(0.0), vec3(0.0));
    light_hue = 0.0;
    var total = 0.0;
    for (var g = 0u; g < n; g++) {
        let byte = (weights[i * words + g / 4u] >> (8u * (g % 4u))) & 255u;
        let at = base + i32(g * LIGHT_PARAMS);
        let share = table(at) * f32(byte) / 255.0;
        if share > 0.0 {
            total += share;
            for (var row = 0; row < 3; row++) {
                let k = at + 1 + row * 3;
                light_camera[row] += share * vec3(table(k), table(k + 1), table(k + 2));
            }
            light_hue += share * table(at + 10);
        }
    }
    let over = max(total, 1.0);
    for (var row = 0; row < 3; row++) {
        light_camera[row] /= over;
    }
    light_hue /= over;
    light_coverage = min(total, 1.0);
}
fn load_delta(i: u32) {
    masked = false;
    light_coverage = 0.0;
    if !V_MASKS {
        return;
    }
    for (var k = 0u; k < LOCAL_LEN; k++) {
        delta[k] = 0.0;
    }
    let n = u32(p(P_MASKS));
    if n == 0u {
        return;
    }
    let words = u32(p(P_MASK_WORDS));
    load_lights(i, n, words);
    let base = offset(P_MASK_DELTAS);
    for (var g = 0u; g < n; g++) {
        let byte = (weights[i * words + g / 4u] >> (8u * (g % 4u))) & 255u;
        if byte > 0u {
            masked = true;
            let w = f32(byte) / 255.0;
            for (var k = 0u; k < LOCAL_LEN; k++) {
                if k == L_HUE {
                    let h = table(base + i32(g * LOCAL_LEN + L_HUE)) * w;
                    let cap = table(base + i32(g * LOCAL_LEN + L_HUE_MAX));
                    delta[L_HUE] += select(h, clamp(h, -cap, cap), cap > 0.0);
                } else if k != L_HUE_MAX {
                    delta[k] += table(base + i32(g * LOCAL_LEN + k)) * w;
                }
            }
        }
    }
}
fn offset(i: u32) -> i32 {
    return i32(params[i]);
}
/// Row-major 3×3 matrix stored at `params[i..i + 9]`.
fn matrix(i: u32) -> mat3x3<f32> {
    return transpose(mat3x3<f32>(
        vec3(p(i), p(i + 1u), p(i + 2u)),
        vec3(p(i + 3u), p(i + 4u), p(i + 5u)),
        vec3(p(i + 6u), p(i + 7u), p(i + 8u)),
    ));
}
fn rem_euclid(x: f32, y: f32) -> f32 {
    let r = x - trunc(x / y) * y;
    return select(r, r + abs(y), r < 0.0);
}
fn powf(x: f32, y: f32) -> f32 {
    if x <= 0.0 {
        return select(0.0, 1.0, y == 0.0);
    }
    return pow(x, y);
}
fn cbrt(x: f32) -> f32 {
    return sign(x) * powf(abs(x), 1.0 / 3.0);
}
fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return powf((v + 0.055) / 1.055, 2.4);
}
fn srgb_encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        return 12.92 * v;
    }
    return 1.055 * powf(max(v, 0.0), 1.0 / 2.4) - 0.055;
}
fn table(i: i32) -> f32 {
    return tables[u32(i)];
}
fn table3(i: i32) -> vec3<f32> {
    return vec3(table(i), table(i + 1), table(i + 2));
}
fn hsv_to_rgb(h: f32, v: f32, s: f32) -> vec3<f32> {
    let c = v * s;
    let x = c * (1.0 - abs(h % 2.0 - 1.0));
    var rgb: vec3<f32>;
    switch u32(h) {
        case 0u: { rgb = vec3(c, x, 0.0); }
        case 1u: { rgb = vec3(x, c, 0.0); }
        case 2u: { rgb = vec3(0.0, c, x); }
        case 3u: { rgb = vec3(0.0, x, c); }
        case 4u: { rgb = vec3(x, 0.0, c); }
        default: { rgb = vec3(c, 0.0, x); }
    }
    return rgb;
}
fn hue_of(rgb: vec3<f32>, max_v: f32, d: f32) -> f32 {
    if d < max(max_v * 1e-5, 1e-9) {
        return 0.0;
    } else if max_v == rgb.x {
        return rem_euclid((rgb.y - rgb.z) / d, 6.0) / 6.0;
    } else if max_v == rgb.y {
        return ((rgb.z - rgb.x) / d + 2.0) / 6.0;
    }
    return ((rgb.x - rgb.y) / d + 4.0) / 6.0;
}

// camera_profiles::Table
struct Table {
    data: i32,
    dims: vec3<u32>,
    srgb: bool,
}
fn table_at(i: u32) -> Table {
    return Table(offset(i), vec3(u32(p(i + 1u)), u32(p(i + 2u)), u32(p(i + 3u))), p(i + 4u) != 0.0);
}
fn table_lookup(t: Table, h: f32, s: f32, v: f32) -> vec3<f32> {
    let coords = vec3(
        rem_euclid(h, 1.0) * f32(t.dims.x),
        clamp(s, 0.0, 1.0) * f32(t.dims.y - 1u),
        clamp(v, 0.0, 1.0) * f32(t.dims.z - 1u),
    );
    let base = vec3<u32>(floor(coords));
    let f = coords - vec3<f32>(base);
    var out = vec3(0.0);
    for (var z = 0u; z < 2u; z++) {
        for (var y = 0u; y < 2u; y++) {
            for (var x = 0u; x < 2u; x++) {
                let ix = (base.x + x) % t.dims.x;
                let iy = min(base.y + y, t.dims.y - 1u);
                let iz = min(base.z + z, t.dims.z - 1u);
                let wx = select(1.0 - f.x, f.x, x == 1u);
                let wy = select(1.0 - f.y, f.y, y == 1u);
                let wz = select(1.0 - f.z, f.z, z == 1u);
                let cell = (iz * t.dims.x + ix) * t.dims.y + iy;
                out += table3(t.data + i32(cell) * 3) * (wx * wy * wz);
            }
        }
    }
    return out;
}
fn table_apply(t: Table, rgb_in: vec3<f32>, other: i32, weight: f32) -> vec3<f32> {
    return table_apply_faded(t, rgb_in, other, weight, false);
}
// `Table::shifted`: HSV through a table's hue shift and saturation and value scales.
fn table_shifted(h: f32, sat: f32, v: f32, delta: vec3<f32>, encoded: bool) -> vec3<f32> {
    let h2 = rem_euclid(h + delta.x / 360.0, 1.0) * 6.0;
    let s = clamp(sat * delta.y, 0.0, 1.0);
    let v2 = select(v * delta.z, srgb_decode(v * delta.z), encoded);
    let c = v2 * s;
    return hsv_to_rgb(h2, v2, s) + (v2 - c);
}
// `Table::apply_faded`: with `fade`, as an ordinary profile's linear look table renders
// in HDR: above scene value 1, channel by channel from the held result to the
// hue-unshifted one over HDR_TABLE_FADE stops, each channel at least HDR_TABLE_FLOOR of
// the held one. An sRGB-encoded table holds its top slice.
fn table_apply_faded(t: Table, rgb_in: vec3<f32>, other: i32, weight: f32, fade: bool) -> vec3<f32> {
    let rgb = max(rgb_in, vec3(0.0));
    let max_v = max(max(rgb.x, rgb.y), rgb.z);
    let min_v = min(min(rgb.x, rgb.y), rgb.z);
    let d = max_v - min_v;
    let h = hue_of(rgb, max_v, d);
    let sat = select(0.0, d / max_v, max_v > 0.0);
    let encoded = t.srgb && t.dims.z > 1u;
    let v = select(max_v, srgb_encode(max_v), encoded);
    var delta = table_lookup(t, h, sat, v);
    if other >= 0 {
        let b = table_lookup(Table(other, t.dims, t.srgb), h, sat, v);
        delta = delta * (1.0 - weight) + b * weight;
    }
    let held = table_shifted(h, sat, v, delta, encoded);
    if !fade || t.srgb {
        return held;
    }
    let w = smoothstep(0.0, HDR_TABLE_FADE, log2(max(max_v, 1e-12)));
    if w <= 0.0 {
        return held;
    }
    let unshifted = table_shifted(h, sat, v, vec3(0.0, delta.y, delta.z), encoded);
    return mix(held, max(unshifted, HDR_TABLE_FLOOR * held), w);
}
/// Piecewise-linear profile tone curve: direct O(1) index when the knots lie on a
/// uniform `[0, 1]` lattice (`V_TONE_UNIFORM`), else `partition_point` binary search.
fn tone_eval(v: f32) -> f32 {
    let base = offset(P_TONE);
    let n = u32(p(P_TONE_COUNT));
    let x = clamp(v, 0.0, 1.0);
    if V_TONE_UNIFORM {
        let f = x * f32(n - 1u);
        let i = min(u32(f), n - 2u);
        let a = table(base + i32(i) * 2 + 1);
        let b = table(base + i32(i) * 2 + 3);
        return a + (b - a) * (f - f32(i));
    }
    var lo = 0u;
    var hi = n;
    while lo < hi {
        let mid = (lo + hi) / 2u;
        if table(base + i32(mid) * 2) <= x {
            lo = mid + 1u;
        } else {
            hi = mid;
        }
    }
    let i = min(max(lo, 1u) - 1u, n - 2u);
    let a = vec2(table(base + i32(i) * 2), table(base + i32(i) * 2 + 1));
    let b = vec2(table(base + i32(i) * 2 + 2), table(base + i32(i) * 2 + 3));
    let t = clamp((x - a.x) / (b.x - a.x), 0.0, 1.0);
    return a.y * (1.0 - t) + b.y * t;
}
/// A 0–1 lookup table of `size + 1` samples, linearly interpolated.
fn lut(base: i32, size: u32, v: f32) -> f32 {
    let f = clamp(v, 0.0, 1.0) * f32(size);
    let i = min(u32(f), size - 1u);
    let a = table(base + i32(i));
    return a + (table(base + i32(i) + 1) - a) * (f - f32(i));
}
/// DNG RGBTone: map the brightest and darkest channels, keep the middle one's position.
fn rgb_tone_values(q: vec3<f32>, a: f32, b: f32, lo: f32, hi: f32) -> vec3<f32> {
    if hi - lo > 1e-8 {
        return a + (b - a) * (q - lo) / (hi - lo);
    }
    return vec3(a);
}
/// The tone curve `pv2012_tone` applies, at `v`: the ACR3 curve sampled at `curve`
/// (`rendered::gpu_tables`), or the profile's when `curve` is below 0.
fn pv2012_curve(curve: i32, v: f32) -> f32 {
    if curve < 0 {
        return tone_eval(v);
    }
    return lut(curve, RENDERED_TONE, v);
}
/// Camera Raw's PV2012 profile tone curve operator (`camera_profiles::pv2012_tone`)
/// with the profile's tone curve.
fn pv2012_tone_eval(q: vec3<f32>) -> vec3<f32> {
    return pv2012_tone(q, -1);
}
fn pv2012_tone(q: vec3<f32>, curve: i32) -> vec3<f32> {
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    let span = hi - lo;
    if span <= 1e-8 {
        return vec3(clamp(pv2012_curve(curve, hi), 0.0, 1.0));
    }
    let mid = max(min(q.x, q.y), min(max(q.x, q.y), q.z));
    let r = clamp((mid - lo) / span, 0.0, 1.0);
    let one_minus_r = 1.0 - r;
    let alpha = 0.5 * r * r * one_minus_r;
    let beta = 0.5 * r * one_minus_r * one_minus_r;
    let x_hi = (1.0 - alpha) * hi + alpha * lo;
    let x_lo = beta * hi + (1.0 - beta) * lo;
    let y_hi = pv2012_curve(curve, x_hi);
    let y_lo = pv2012_curve(curve, x_lo);
    let denom = 1.0 - alpha - beta;
    let o_hi = clamp(((1.0 - beta) * y_hi - alpha * y_lo) / denom, 0.0, 1.0);
    let o_lo = clamp((-beta * y_hi + (1.0 - alpha) * y_lo) / denom, 0.0, 1.0);
    return o_lo + (o_hi - o_lo) * ((q - lo) / span);
}
fn enhanced_curve(rgb: vec3<f32>) -> vec3<f32> {
    let q = vec3(
        srgb_encode(clamp(rgb.x, 0.0, 1.0)),
        srgb_encode(clamp(rgb.y, 0.0, 1.0)),
        srgb_encode(clamp(rgb.z, 0.0, 1.0)),
    );
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(max(q.x, q.y), q.z), 0.0);
    let base = offset(P_ENH_CURVE);
    let r = rgb_tone_values(q, lut(base, 4096u, lo), lut(base, 4096u, hi), lo, hi);
    return vec3(srgb_decode(r.x), srgb_decode(r.y), srgb_decode(r.z));
}
// camera_profiles::overrange: DNG 1.7's encoding of linear values, white at about
// 0.502 and 16 at 1, which an HDR profile's tables and curve read.
fn overrange_encode(x_in: f32) -> f32 {
    let x = max(x_in, 0.0);
    return x * (256.0 + x) / (256.0 * (1.0 + x));
}
fn overrange_decode(y_in: f32) -> f32 {
    let y = max(y_in, 0.0);
    return 16.0 * y / (sqrt(64.0 * y * y - 127.0 * y + 64.0) + 8.0 - 8.0 * y);
}
// Table::apply_overrange: a 3D table looks up overrange-encoded values; a 2D one
// (a single value division) the values as they are, not negative.
fn table_apply_overrange(t: Table, rgb: vec3<f32>, other: i32, weight: f32) -> vec3<f32> {
    if t.dims.z > 1u {
        let e = vec3(overrange_encode(rgb.x), overrange_encode(rgb.y), overrange_encode(rgb.z));
        let out = table_apply(t, e, other, weight);
        return vec3(overrange_decode(out.x), overrange_decode(out.y), overrange_decode(out.z));
    }
    return table_apply(t, max(rgb, vec3(0.0)), other, weight);
}
// An HDR profile's curve on an overrange-encoded value: the profile's curve up to 1,
// and on with its slope at 1 above it (`CameraProfile::finish_hdr`).
fn overrange_tone(x: f32) -> f32 {
    if x <= 1.0 {
        return tone_eval(x);
    }
    let top = tone_eval(1.0);
    return top + (x - 1.0) * (top - tone_eval(0.999)) / 0.001;
}
// hdr_look::encode and decode: sRGB up to white, C1-logarithmic to LOOK_KNEE,
// and C1-linear above LOOK_KNEE.
fn look_encode(x: f32) -> f32 {
    if x <= 1.0 {
        return srgb_encode(max(x, 0.0));
    }
    if x <= LOOK_KNEE {
        return 1.0 + LOOK_SCALE * log((x + LOOK_OFFSET) / (1.0 + LOOK_OFFSET));
    }
    return LOOK_KNEE_ENCODED + (x - LOOK_KNEE) / LOOK_TOP_SLOPE;
}
fn look_decode(e: f32) -> f32 {
    if e <= 1.0 {
        return srgb_decode(max(e, 0.0));
    }
    if e <= LOOK_KNEE_ENCODED {
        return (1.0 + LOOK_OFFSET) * exp((e - 1.0) / LOOK_SCALE) - LOOK_OFFSET;
    }
    return LOOK_KNEE + LOOK_TOP_SLOPE * (e - LOOK_KNEE_ENCODED);
}
// LookTone::evaluate: a look curve (`evaluate_as_look`) with samples at `curve` and
// its rule at `tone` (as `P_HDR_LOOK`) on an encoded value, and above where it ends,
// its lift held or its last slope.
fn look_tone(curve: i32, tone: u32, e: f32) -> f32 {
    let kind = p(tone);
    if kind == 1.0 {
        if e <= p(tone + 1u) {
            return lut(curve, 4096u, e);
        }
        return min(e + p(tone + 2u), look_encode(LOOK_PEAK));
    }
    if e <= 1.0 {
        return lut(curve, 4096u, e);
    }
    return lut(curve, 4096u, 1.0) + p(tone + 1u) * (e - 1.0);
}
fn look_eval(e: f32) -> f32 {
    return look_tone(offset(P_ENH_CURVE), P_HDR_LOOK, e);
}
// tone::LookChannels::apply: the look's channel curves, each on its own channel, after
// the user's curves.
fn look_channels(rgb: vec3<f32>) -> vec3<f32> {
    var out = rgb;
    for (var c = 0u; c < 3u; c++) {
        let tone = P_HDR_LOOK_CHANNELS + 3u * c;
        if p(tone) != 0.0 {
            out[c] = look_decode(look_tone(offset(P_ENH_CHANNELS + c), tone, look_encode(out[c])));
        }
    }
    return out;
}
// LookTone::apply: DNG RGBTone with the look's curve on encoded values.
fn look_apply(rgb: vec3<f32>) -> vec3<f32> {
    let q = vec3(look_encode(rgb.x), look_encode(rgb.y), look_encode(rgb.z));
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(max(q.x, q.y), q.z), 0.0);
    let a = look_eval(lo);
    let b = look_eval(hi);
    var out = vec3(b);
    if hi - lo > 1e-8 {
        out = a + (b - a) * (q - lo) / (hi - lo);
    }
    return vec3(look_decode(out.x), look_decode(out.y), look_decode(out.z));
}
// RGBTone on look-encoded values (`hdr_look::encode`), the darkest and brightest
// channels through `curve` (0 Contrast, 1 the parametric curve).
fn encoded_tone(q: vec3<f32>, curve: u32) -> vec3<f32> {
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(max(q.x, q.y), q.z), 0.0);
    let a = encoded_curve(curve, lo);
    let b = encoded_curve(curve, hi);
    if hi - lo > 1e-8 {
        return a + (b - a) * (q - lo) / (hi - lo);
    }
    return vec3(b);
}
// curve::apply_master_unbounded_above's C1-smooth hue-preserving master point curve
// on look-encoded values (no upper bound at white).
fn smooth_master_hdr(q: vec3<f32>) -> vec3<f32> {
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    let diff = hi - lo;
    if diff <= 1e-8 {
        return vec3(max(encoded_curve(2u, lo), 0.0));
    }
    let mid = clamp(q.x + q.y + q.z - lo - hi, lo, hi);
    let h = (mid - lo) / diff;
    let u = 0.5 * h * (1.0 - h);
    let fa = encoded_curve(2u, lo + u * (hi - mid));
    let fb = encoded_curve(2u, hi - u * (mid - lo));
    let span = (fb - fa) / (1.0 - u);
    let a = max(fa - span * u * (1.0 - h), 0.0);
    let b = max(fb + span * u * h, 0.0);
    return a + (b - a) * ((q - lo) / diff);
}
fn encoded_curve(curve: u32, e: f32) -> f32 {
    if curve == 0u {
        // HdrContrast::evaluate: its table up to four stops above white, then on along
        // its slope in linear light.
        let end = look_encode(HDR_CONTRAST_TOP);
        if e > end {
            return look_encode(p(P_HDR_CONTRAST + 1u) + p(P_HDR_CONTRAST + 2u) * (look_decode(e) - HDR_CONTRAST_TOP));
        }
        let f = max(e, 0.0) / end * HDR_CONTRAST_SAMPLES;
        let i = min(floor(f), HDR_CONTRAST_SAMPLES - 1.0);
        let base = offset(P_HDR_CONTRAST) + i32(i);
        return mix(table(base), table(base + 1), f - i);
    }
    if curve == 1u {
        // hdr_curve::parametric: the curve over 0–encode(16), the identity above.
        let top = look_encode(LOOK_PEAK);
        if e >= top {
            return e;
        }
        return lut(offset(P_PARAMETRIC_LUT), 1024u, max(e, 0.0) / top) * top;
    }
    // HdrPointCurve::evaluate: the curve up to its last point, then on along its end
    // slope. Its samples go up to white, or to that point when it is above white.
    let start = p(P_HDR_CURVES + 2u);
    if e <= start {
        return lut(offset(P_MASTER), 4096u, e / max(start, 1.0));
    }
    return p(P_HDR_CURVES + 3u) + p(P_HDR_CURVES + 4u) * (e - start);
}
// HdrCurves::apply's last step on channel `c`'s encoded value: its own curve, when it
// applies (HdrChannelCurve::evaluate), decoded.
fn hdr_channel(c: u32, e: f32) -> f32 {
    let at = P_HDR_CHANNELS + 4u * c;
    var q = e;
    if p(at) != 0.0 {
        let start = p(at + 1u);
        if e <= start {
            q = lut(offset(P_CHANNELS + c), 4096u, e / max(start, 1.0));
        } else {
            q = p(at + 2u) + p(at + 3u) * (e - start);
        }
        if e <= HDR_CURVE_TOP || p(at) == 2.0 {
            q = min(q, HDR_CURVE_TOP);
        }
    }
    return min(look_decode(q), HDR_CURVE_CEILING);
}
// hdr_curve::levels on a look-encoded value: the SDR Levels up to white, then on
// along their slope there.
fn hdr_levels(e: f32) -> f32 {
    let black = p(P_LEVELS);
    let white = p(P_LEVELS + 1u);
    let midtone = p(P_LEVELS + 2u);
    let at = min(e, 1.0);
    let sdr = pow(clamp((at - black) / (white - black), 0.0, 1.0), 1.0 / midtone);
    if e <= 1.0 {
        return sdr;
    }
    var slope = 0.0;
    if white >= 1.0 {
        slope = 1.0 / (midtone * (1.0 - black));
    }
    return sdr + slope * (e - 1.0);
}
// HdrContrast::apply, then HdrCurves::apply: linear ProPhoto, not negative, in and out.
fn hdr_tone_controls(rgb: vec3<f32>) -> vec3<f32> {
    var out = rgb;
    if offset(P_HDR_CONTRAST) >= 0 {
        let q = vec3(look_encode(out.x), look_encode(out.y), look_encode(out.z));
        let c = encoded_tone(q, 0u);
        out = max(vec3(look_decode(c.x), look_decode(c.y), look_decode(c.z)), vec3(0.0));
    }
    if p(P_HDR_CURVES) != 0.0 {
        var q = vec3(look_encode(out.x), look_encode(out.y), look_encode(out.z));
        if p(P_HDR_CURVES + 1u) != 0.0 {
            q = vec3(hdr_levels(q.x), hdr_levels(q.y), hdr_levels(q.z));
        }
        if offset(P_PARAMETRIC_LUT) >= 0 {
            q = encoded_tone(q, 1u);
        }
        if offset(P_MASTER) >= 0 && p(P_HDR_CURVES + 2u) >= 0.0 {
            let input = q;
            var m = smooth_master_hdr(input);
            if p(P_REFINE_SATURATION) < 1.0 {
                let per = vec3(
                    max(encoded_curve(2u, input.x), 0.0),
                    max(encoded_curve(2u, input.y), 0.0),
                    max(encoded_curve(2u, input.z), 0.0),
                );
                m = refine_saturation_hdr(input, m, per);
            }
            q = m;
        }
        out = vec3(hdr_channel(0u, q.x), hdr_channel(1u, q.y), hdr_channel(2u, q.z));
    }
    return look_channels(out);
}
// color_mixer::lookup_with on a grid of changes (three floats a cell) at HSV `h`, `s`,
// `v`, or of value factors (`scalar`, one float a cell, in the third component).
fn mixer_lookup(base: i32, h: f32, s: f32, v: f32, scalar: bool) -> vec3<f32> {
    let fh = rem_euclid(h, 1.0) * 36.0 - 0.5;
    let fs = clamp(sqrt(clamp(s, 0.0, 1.0)) * 6.0 - 0.5, 0.0, 5.0);
    let fv = clamp(powf(clamp(v, 0.0, 1.0), 0.45) * 6.0 - 0.5, 0.0, 5.0);
    let h0 = floor(fh);
    let th = fh - h0;
    let ts = fract(fs);
    let tv = fract(fv);
    let s0 = u32(fs);
    let v0 = u32(fv);
    let s1 = min(s0 + 1u, 5u);
    let v1 = min(v0 + 1u, 5u);
    var out = vec3(0.0);
    for (var dh = 0; dh < 2; dh++) {
        let hi = u32(rem_euclid(h0 + f32(dh), 36.0));
        let wh = select(1.0 - th, th, dh == 1);
        for (var k = 0u; k < 2u; k++) {
            let si = select(s0, s1, k == 1u);
            let ws = select(1.0 - ts, ts, k == 1u);
            for (var m = 0u; m < 2u; m++) {
                let vi = select(v0, v1, m == 1u);
                let wv = select(1.0 - tv, tv, m == 1u);
                let cell = i32((hi * 6u + si) * 6u + vi);
                if scalar {
                    out.z += table(base + cell) * (wh * ws * wv);
                } else {
                    out += table3(base + cell * 3) * (wh * ws * wv);
                }
            }
        }
    }
    return out;
}
// color_mixer::tables_in with `Lookup::Hdr`: the changes looked up at the color's
// value up to HDR_MIX_VALUE, and the same above it; with `fading` (a grid of Vibrance's
// value factors, or -1) those factors at the color's own value, faded out from
// HDR_MIX_FADE to white; with `luminance` (band Luminance's changes, or -1) those
// changes looked up at the color's value up to HDR_LUMINANCE_VALUE, their value on each
// ProPhoto channel, faded out by its scene level (`scene`, as the other changes change
// it) from HDR_LUMINANCE_FADE to white. Linear sRGB primaries in and out.
fn mixer_hdr(rgb: vec3<f32>, base: i32, fading: i32, luminance: i32, scene: vec3<f32>) -> vec3<f32> {
    let q = max(RGB_TO_PRO * rgb, vec3(0.0));
    let max_v = max(max(max(q.x, q.y), q.z), 0.0);
    let min_v = min(min(q.x, q.y), q.z);
    if max_v <= 1e-6 {
        return rgb;
    }
    let d = max_v - min_v;
    let h = hue_of(q, max_v, d);
    let s = d / max_v;
    let low = min(max_v, HDR_MIX_VALUE);
    var delta = mixer_lookup(base, h, s, low, false);
    if fading >= 0 {
        let fade = clamp((1.0 - max_v) / (1.0 - HDR_MIX_FADE), 0.0, 1.0);
        delta.z = delta.z - mixer_lookup(fading, h, s, low, true).z
            + fade * mixer_lookup(fading, h, s, max_v, true).z;
    }
    var lum = 0.0;
    if luminance >= 0 {
        // Band Luminance's whole change at its own lookup value; its value factor
        // applies per channel below.
        let within = mixer_lookup(luminance, h, s, low, false);
        let own = mixer_lookup(luminance, h, s, min(max_v, HDR_LUMINANCE_VALUE), false);
        let keep = 1.0 - clamp((max_v - HDR_LUMINANCE_VALUE) / (1.0 - HDR_LUMINANCE_VALUE), 0.0, 1.0);
        delta = vec3(delta.x + keep * (own.x - within.x), delta.y + keep * (own.y - within.y), delta.z - within.z);
        lum = own.z;
    }
    let h2 = rem_euclid(h + delta.x, 1.0) * 6.0;
    let s2 = clamp(s * exp2(delta.y), 0.0, 1.0);
    let v = max_v * exp2(delta.z);
    let c = v * s2;
    var out = hsv_to_rgb(h2, v, s2) + (v - c);
    if lum != 0.0 {
        // Band Luminance by each channel's scene level as the other changes change
        // it, none from white up.
        let level = select(out, max(scene, vec3(0.0)) * out / max(q, vec3(1e-9)), q > vec3(1e-9));
        let w = clamp((vec3(1.0) - level) / (1.0 - HDR_LUMINANCE_FADE), vec3(0.0), vec3(1.0));
        // Darkening grows with the color's brightest channel towards white.
        let top = max(max(level.x, level.y), level.z);
        let t = clamp((top - HDR_LUMINANCE_DARKEN_FROM) / (1.0 - HDR_LUMINANCE_DARKEN_FROM), 0.0, 1.0);
        // Brightening grows with its luminance where the profile's curve brightens it
        // (color_mixer::hdr_luminance_lift).
        let lw = vec3(0.2880402, 0.7118741, 0.0000857);
        let scene_y = max(dot(level, lw), 1e-6);
        let lift = clamp((scene_y - HDR_LUMINANCE_LIFT_FROM) / (HDR_LUMINANCE_FADE - HDR_LUMINANCE_LIFT_FROM), 0.0, 1.0)
            * clamp(log2(max(dot(out, lw) / scene_y, 1e-6)) / HDR_LUMINANCE_LIFT_CURVE, 0.0, 1.0);
        let l = select(lum * (1.0 + HDR_LUMINANCE_LIFT * lift), lum * (1.0 + HDR_LUMINANCE_DARKEN * t), lum < 0.0);
        out = out * exp2(l * w);
    }
    return PRO_TO_RGB * out;
}
// HdrFinish::finish's color stage: the color mixer (with Saturation's fade to the
// gray source's luminance), the black & white mix's gray (unclipped above white), a
// look's RGB table, then color grading.
// Linear ProPhoto, not negative, in and out.
fn hdr_colour_stage(pro: vec3<f32>, scene: vec3<f32>) -> vec3<f32> {
    let grid = offset(P_MIXER);
    let gray = offset(P_GRAY_GRID);
    let table = offset(P_RGB) >= 0 && p(P_RGB + 5u) != 0.0;
    let graded = offset(P_GRADE) >= 0;
    if grid < 0 && gray < 0 && !table && !graded {
        return pro;
    }
    var rgb = PRO_TO_RGB * pro;
    if grid >= 0 {
        var mixed = mixer_hdr(rgb, grid, offset(P_HDR_MIXER), offset(P_HDR_MIXER + 2u), scene);
        let fade = p(P_SATURATION_GRAY);
        if fade != 0.0 {
            var source = rgb;
            if offset(P_GRAY_SOURCE) >= 0 {
                source = mixer_hdr(rgb, offset(P_GRAY_SOURCE), offset(P_HDR_MIXER + 1u), offset(P_HDR_MIXER + 3u), scene);
            }
            let y = dot(source, vec3(0.2126, 0.7152, 0.0722));
            mixed = mixed + fade * (y - mixed);
        }
        rgb = mixed;
    }
    // Black & white: the gray first, then a look's table and grading tone it, as in
    // SDR (#1187).
    if gray >= 0 {
        let scaled = mixer_hdr(max(rgb, vec3(0.0)), gray, -1, -1, vec3(0.0));
        rgb = vec3(max(dot(scaled, vec3(0.2126, 0.7152, 0.0722)), 0.0));
    }
    if table {
        rgb = rgb_table_hdr(rgb);
    }
    // Color grading follows the color mixer and a look's RGB table, as in SDR.
    if graded {
        rgb = PRO_TO_RGB * grade_hdr(RGB_TO_PRO * rgb);
    }
    return max(RGB_TO_PRO * rgb, vec3(0.0));
}
// The HDR tone curve (`HdrTone::evaluate`): identity for non-brightening curves,
// or the profile's own curve up to `start` in `hdr_look::encode` space and straight
// along its tangent slope above it.
fn hdr_curve(x: f32) -> f32 {
    if !(x > 0.0) {
        return 0.0;
    }
    if p(P_HDR + 1u) == 1.0 {
        return x;
    }
    let e = look_encode(x);
    let start = p(P_HDR + 2u);
    if e <= start {
        return tone_eval(x);
    }
    return look_decode(p(P_HDR + 3u) + p(P_HDR + 4u) * (e - start));
}
// CameraProfile::finish_hdr, then `HdrFinish::finish` without what follows the
// profile: the profile's look table (on overrange-encoded values for an HDR profile),
// a look's table (always so), the HDR tone curve DNG RGBTone fashion (an HDR profile's
// own on encoded values, else the measured extension, channel by channel above white),
// then the look's curve; linear
// ProPhoto in and out, not negative.
fn hdr_finish(pro: vec3<f32>) -> vec3<f32> {
    let hdr_profile = p(P_HDR_PROFILE) != 0.0;
    var q = max(pro, vec3(0.0));
    if offset(P_LOOK) >= 0 {
        if hdr_profile {
            q = table_apply_overrange(table_at(P_LOOK), q, -1, 0.0);
        } else {
            q = table_apply_faded(table_at(P_LOOK), q, -1, 0.0, true);
        }
    }
    if offset(P_ENH) >= 0 {
        q = table_apply_overrange(table_at(P_ENH), q, -1, 0.0);
    }
    q = max(q, vec3(0.0));
    if hdr_profile {
        q = vec3(overrange_encode(q.x), overrange_encode(q.y), overrange_encode(q.z));
    }
    let low = min(min(q.x, q.y), q.z);
    let high = max(max(q.x, q.y), q.z);
    var a: f32;
    var b: f32;
    if hdr_profile {
        a = overrange_tone(low);
        b = overrange_tone(high);
    } else {
        a = hdr_curve(low);
        b = hdr_curve(high);
    }
    var out = vec3(b);
    if high - low > 1e-8 {
        out = a + (b - a) * (q - low) / (high - low);
    }
    if hdr_profile {
        out = vec3(overrange_decode(out.x), overrange_decode(out.y), overrange_decode(out.z));
    } else {
        // Each channel through the curve from half white to white of RGBTone's largest
        // (`hdr_tone::channels_above_white`).
        let top = max(max(max(out.x, out.y), out.z), 1e-12);
        let t = smoothstep(HDR_PER_CHANNEL.x, HDR_PER_CHANNEL.y, log2(top));
        if t > 0.0 {
            out = mix(out, vec3(hdr_curve(q.x), hdr_curve(q.y), hdr_curve(q.z)), t);
        }
    }
    if p(P_HDR_LOOK) != 0.0 {
        out = look_apply(out);
    }
    // Contrast and the tone curves follow the profile and its look, and the color
    // stage follows them.
    return hdr_colour_stage(max(hdr_tone_controls(max(out, vec3(0.0))), vec3(0.0)), pro);
}
// CameraProfile::finish: linear ProPhoto in, linear sRGB primaries out.
// color_mixer::apply_raw_saturation: Camera Raw 18.7's RAW SDR Saturation in linear
// ProPhoto RGB, before the profile's look tables and tone curve.
fn raw_saturation(pro: vec3<f32>, saturation: f32) -> vec3<f32> {
    if saturation == 0.0 {
        return pro;
    }
    let w = vec3(0.2880402, 0.7118741, 0.0000857);
    let p = max(pro, vec3(0.0));
    let y = dot(p, w);
    let scale = max(max(p.x, max(p.y, p.z)), 1.0);
    let k = 1.0 + clamp(saturation, -1.0, 1.0);
    let lim = scale * (vec3(1.0) - w);
    return max(vec3(y) + clamp(k * (p - vec3(y)), -lim, lim), vec3(0.0));
}
// color_mixer::RawVibrance::apply: RAW SDR Vibrance in linear ProPhoto HSV, after the
// profile's look tables and before its tone curve (36 × 12 × 11 grid of [sf, vf]).
fn raw_vibrance(pro: vec3<f32>, base: i32) -> vec3<f32> {
    let q = max(pro, vec3(0.0));
    let mx = max(q.x, max(q.y, q.z));
    if mx <= 1e-6 {
        return pro;
    }
    let mn = min(q.x, min(q.y, q.z));
    let d = mx - mn;
    let h = hue_of(q, mx, d);
    let s = d / mx;
    var sat_axis = array<f32, 12>(0.0, 0.02, 0.06, 0.12, 0.20, 0.32, 0.45, 0.58, 0.70, 0.82, 0.91, 1.0);
    var val_axis = array<f32, 11>(0.0, 0.004, 0.015, 0.04, 0.08, 0.16, 0.30, 0.50, 0.75, 0.95, 1.0);
    let fh = rem_euclid(h, 1.0) * 36.0;
    let h0 = i32(floor(fh)) % 36;
    let h1 = (h0 + 1) % 36;
    let wh = fh - floor(fh);

    let sc = clamp(s, 0.0, 1.0);
    var s1 = 11;
    for (var i = 1; i < 12; i++) {
        if sat_axis[i] >= sc {
            s1 = i;
            break;
        }
    }
    let s0 = s1 - 1;
    let ws = clamp((sc - sat_axis[s0]) / max(sat_axis[s1] - sat_axis[s0], 1e-12), 0.0, 1.0);

    let vc = clamp(mx, 0.0, 1.0);
    var v1 = 10;
    for (var i = 1; i < 11; i++) {
        if val_axis[i] >= vc {
            v1 = i;
            break;
        }
    }
    let v0 = v1 - 1;
    let wv = clamp((vc - val_axis[v0]) / max(val_axis[v1] - val_axis[v0], 1e-12), 0.0, 1.0);

    var out = vec2(0.0);
    for (var dh = 0; dh < 2; dh++) {
        let a = select(1.0 - wh, wh, dh == 1);
        let hi = select(h0, h1, dh == 1);
        for (var ds = 0; ds < 2; ds++) {
            let b = select(1.0 - ws, ws, ds == 1);
            let si = select(s0, s1, ds == 1);
            for (var dv = 0; dv < 2; dv++) {
                let c = select(1.0 - wv, wv, dv == 1);
                let vi = select(v0, v1, dv == 1);
                let idx = base + ((hi * 12 + si) * 11 + vi) * 2;
                out += a * b * c * vec2(table(idx), table(idx + 1));
            }
        }
    }
    let h6 = rem_euclid(h, 1.0) * 6.0;
    let s_out = clamp(s * out.x, 0.0, 1.0);
    let v_out = max(mx * out.y, 0.0);
    let c = v_out * s_out;
    let x = c * (1.0 - abs(rem_euclid(h6, 2.0) - 1.0));
    let sector = u32(h6);
    var rgb: vec3<f32>;
    switch sector {
        case 0u: { rgb = vec3(c, x, 0.0); }
        case 1u: { rgb = vec3(x, c, 0.0); }
        case 2u: { rgb = vec3(0.0, c, x); }
        case 3u: { rgb = vec3(0.0, x, c); }
        case 4u: { rgb = vec3(x, 0.0, c); }
        default: { rgb = vec3(c, 0.0, x); }
    }
    return rgb + vec3(v_out - c);
}
// color_mixer::RawHsl::apply: Camera Raw's RAW SDR Color Mixer (HSL) in C¹-smooth
// linear ProPhoto HSL, after `raw_vibrance` and before `ProfileToneCurve`.
fn raw_hsl_bilerp_pos(base: i32, knot: i32, s0: i32, s1: i32, ws: f32, v0: i32, v1: i32, wv: f32) -> f32 {
    let kb = base + knot * 256;
    let r0 = mix(table(kb + v0 * 16 + s0), table(kb + v0 * 16 + s1), ws);
    let r1 = mix(table(kb + v1 * 16 + s0), table(kb + v1 * 16 + s1), ws);
    return mix(r0, r1, wv);
}
fn raw_hsl_bilerp_lum(base: i32, knot: i32, s0: i32, s1: i32, ws: f32, v0: i32, v1: i32, wv: f32) -> vec2<f32> {
    let kb = base + knot * 512;
    let i00 = kb + (v0 * 16 + s0) * 2;
    let i01 = kb + (v0 * 16 + s1) * 2;
    let i10 = kb + (v1 * 16 + s0) * 2;
    let i11 = kb + (v1 * 16 + s1) * 2;
    let r0 = mix(vec2(table(i00), table(i00 + 1)), vec2(table(i01), table(i01 + 1)), ws);
    let r1 = mix(vec2(table(i10), table(i10 + 1)), vec2(table(i11), table(i11 + 1)), ws);
    return mix(r0, r1, wv);
}
fn raw_hsl(pro: vec3<f32>, sliders_base: i32, pos_base: i32, lum_base: i32) -> vec3<f32> {
    let q = max(pro, vec3(0.0));
    let mx = max(q.x, max(q.y, q.z));
    if mx <= 1e-6 {
        return pro;
    }
    let mn = min(q.x, min(q.y, q.z));
    let d = mx - mn;
    if d < 1e-7 {
        return pro;
    }
    var h6 = 0.0;
    if mx == q.x {
        h6 = rem_euclid((q.y - q.z) / d, 6.0);
    } else if mx == q.y {
        h6 = (q.z - q.x) / d + 2.0;
    } else {
        h6 = (q.x - q.y) / d + 4.0;
    }
    let h_deg = rem_euclid(h6 * 60.0, 360.0);

    var b0: i32;
    var b1: i32;
    var start: f32;
    var span: f32;
    if h_deg < 30.0 {
        b0 = 0; b1 = 1; start = 0.0; span = 30.0;
    } else if h_deg < 55.0 {
        b0 = 1; b1 = 2; start = 30.0; span = 25.0;
    } else if h_deg < 95.0 {
        b0 = 2; b1 = 3; start = 55.0; span = 40.0;
    } else if h_deg < 160.0 {
        b0 = 3; b1 = 4; start = 95.0; span = 65.0;
    } else if h_deg < 230.0 {
        b0 = 4; b1 = 5; start = 160.0; span = 70.0;
    } else if h_deg < 275.0 {
        b0 = 5; b1 = 6; start = 230.0; span = 45.0;
    } else if h_deg < 330.0 {
        b0 = 6; b1 = 7; start = 275.0; span = 55.0;
    } else {
        b0 = 7; b1 = 0; start = 330.0; span = 30.0;
    }
    let u_band = clamp((h_deg - start) / span, 0.0, 1.0);
    let w1 = u_band * u_band * (3.0 - 2.0 * u_band);
    let w0 = 1.0 - w1;

    var max_pos = array<f32, 8>(30.0, 30.0, 36.0, 58.5, 63.0, 40.5, 49.5, 30.0);
    var max_neg = array<f32, 8>(30.0, 30.0, 30.0, 36.0, 58.5, 63.0, 40.5, 49.5);
    let h_s0 = table(sliders_base + b0 * 3);
    let s_s0 = table(sliders_base + b0 * 3 + 1);
    let l_s0 = table(sliders_base + b0 * 3 + 2);
    let h_s1 = table(sliders_base + b1 * 3);
    let s_s1 = table(sliders_base + b1 * 3 + 1);
    let l_s1 = table(sliders_base + b1 * 3 + 2);
    let sh0 = h_s0 * select(max_neg[b0], max_pos[b0], h_s0 >= 0.0);
    let sh1 = h_s1 * select(max_neg[b1], max_pos[b1], h_s1 >= 0.0);
    let dh = w0 * sh0 + w1 * sh1;
    let s_eff = clamp(w0 * s_s0 + w1 * s_s1, -1.0, 1.0);
    let l_eff = clamp(w0 * l_s0 + w1 * l_s1, -1.0, 1.0);
    if dh == 0.0 && s_eff == 0.0 && l_eff == 0.0 {
        return pro;
    }

    let md = q.x + q.y + q.z - mn - mx;
    let t = clamp((md - mn) / d, 0.0, 1.0);
    let t1 = t * (1.0 - t);
    var l_sm = 0.5 * (mx + mn) + 0.25 * d * t1 * (1.0 - 2.0 * t);
    var c_sm = d * (1.0 - 0.5 * t1);
    var v_sm = l_sm + 0.5 * c_sm;
    var s_sm = select(0.0, clamp(c_sm / v_sm, 0.0, 1.0), v_sm > 1e-9);

    var sat_axis = array<f32, 16>(0.0, 0.02, 0.06, 0.12, 0.20, 0.28, 0.36, 0.45, 0.54, 0.63, 0.72, 0.80, 0.87, 0.93, 0.97, 1.0);
    var val_axis = array<f32, 16>(0.0, 0.004, 0.012, 0.03, 0.06, 0.11, 0.18, 0.27, 0.38, 0.50, 0.62, 0.74, 0.84, 0.92, 0.97, 1.0);

    // 1. Band Luminance.
    if l_eff != 0.0 && lum_base >= 0 {
        let sc = clamp(s_sm, 0.0, 1.0);
        var s1 = 15;
        for (var i = 1; i < 16; i++) {
            if sat_axis[i] >= sc {
                s1 = i;
                break;
            }
        }
        let s0 = s1 - 1;
        let ws = clamp((sc - sat_axis[s0]) / max(sat_axis[s1] - sat_axis[s0], 1e-12), 0.0, 1.0);
        let vc = clamp(v_sm, 0.0, 1.0);
        var v1 = 15;
        for (var i = 1; i < 16; i++) {
            if val_axis[i] >= vc {
                v1 = i;
                break;
            }
        }
        let v0 = v1 - 1;
        let wv = clamp((vc - val_axis[v0]) / max(val_axis[v1] - val_axis[v0], 1e-12), 0.0, 1.0);

        let u = (l_eff + 1.0) * 4.0;
        let k0 = min(i32(floor(u)), 7);
        let k1 = min(k0 + 1, 8);
        let kt = clamp(u - f32(k0), 0.0, 1.0);
        var f0 = vec2(1.0);
        if k0 != 4 {
            let idx0 = select(k0 - 1, k0, k0 < 4);
            f0 = raw_hsl_bilerp_lum(lum_base, idx0, s0, s1, ws, v0, v1, wv);
        }
        var f1 = vec2(1.0);
        if k1 != 4 {
            let idx1 = select(k1 - 1, k1, k1 < 4);
            f1 = raw_hsl_bilerp_lum(lum_base, idx1, s0, s1, ws, v0, v1, wv);
        }
        let sf = powf(max(f0.x, 1e-4), 1.0 - kt) * powf(max(f1.x, 1e-4), kt);
        let vf = powf(max(f0.y, 1e-4), 1.0 - kt) * powf(max(f1.y, 1e-4), kt);
        v_sm *= vf;
        s_sm = clamp(s_sm * sf, 0.0, 1.0);
        c_sm = s_sm * v_sm;
        l_sm = v_sm - 0.5 * c_sm;
    }

    // 2. Band Saturation.
    if s_eff < 0.0 {
        c_sm *= 1.0 + s_eff;
    } else if s_eff > 0.0 && pos_base >= 0 {
        let sc = clamp(s_sm, 0.0, 1.0);
        var s1 = 15;
        for (var i = 1; i < 16; i++) {
            if sat_axis[i] >= sc {
                s1 = i;
                break;
            }
        }
        let s0 = s1 - 1;
        let ws = clamp((sc - sat_axis[s0]) / max(sat_axis[s1] - sat_axis[s0], 1e-12), 0.0, 1.0);
        let vc = clamp(v_sm, 0.0, 1.0);
        var v1 = 15;
        for (var i = 1; i < 16; i++) {
            if val_axis[i] >= vc {
                v1 = i;
                break;
            }
        }
        let v0 = v1 - 1;
        let wv = clamp((vc - val_axis[v0]) / max(val_axis[v1] - val_axis[v0], 1e-12), 0.0, 1.0);

        let u = s_eff * 4.0;
        let k0 = min(i32(floor(u)), 3);
        let k1 = min(k0 + 1, 4);
        let kt = clamp(u - f32(k0), 0.0, 1.0);
        var f0 = 1.0;
        if k0 > 0 {
            f0 = raw_hsl_bilerp_pos(pos_base, k0 - 1, s0, s1, ws, v0, v1, wv);
        }
        let f1 = raw_hsl_bilerp_pos(pos_base, k1 - 1, s0, s1, ws, v0, v1, wv);
        let sf = powf(max(f0, 1e-4), 1.0 - kt) * powf(max(f1, 1e-4), kt);
        s_sm = clamp(s_sm * sf, 0.0, 1.0);
        c_sm = s_sm * v_sm;
        l_sm = v_sm - 0.5 * c_sm;
    }

    // 3. Hue rotation and closed-form inverse to linear ProPhoto RGB.
    let h_out = rem_euclid(h_deg + dh, 360.0);
    let h6_out = h_out / 60.0;
    let sec = u32(floor(h6_out)) % 6u;
    let f = h6_out - floor(h6_out);
    let t_out = select(1.0 - f, f, (sec % 2u) == 0u);
    let t1_out = t_out * (1.0 - t_out);
    let c_out = c_sm / (1.0 - 0.5 * t1_out);
    let l_out = l_sm - 0.25 * c_out * t1_out * (1.0 - 2.0 * t_out);
    let v_ceil = max(mx, 1.0);
    let mn_out = max(l_out - 0.5 * c_out, 0.0);
    let mx_out = max(min(l_out + 0.5 * c_out, v_ceil), mn_out);
    let md_out = mn_out + t_out * (mx_out - mn_out);
    switch sec {
        case 0u: { return vec3(mx_out, md_out, mn_out); }
        case 1u: { return vec3(md_out, mx_out, mn_out); }
        case 2u: { return vec3(mn_out, mx_out, md_out); }
        case 3u: { return vec3(mn_out, md_out, mx_out); }
        case 4u: { return vec3(md_out, mn_out, mx_out); }
        default: { return vec3(mx_out, mn_out, md_out); }
    }
}
fn table_apply_sdr(t: Table, rgb_in: vec3<f32>, is_enh: bool) -> vec3<f32> {
    let rgb = max(rgb_in, vec3(0.0));
    let max_v = max(max(rgb.x, rgb.y), rgb.z);
    let min_v = min(min(rgb.x, rgb.y), rgb.z);
    let d = max_v - min_v;
    let h = hue_of(rgb, max_v, d);
    let sat = select(0.0, d / max_v, max_v > 0.0);
    let encoded = t.srgb && t.dims.z > 1u;
    let v = select(max_v, srgb_encode(max_v), encoded);
    var delta: vec3<f32>;
    if is_enh {
        delta = lookup_enh_sdr(t.data, t.dims, h, sat, v);
    } else {
        delta = lookup_look_sdr(t.data, t.dims, h, sat, v);
    }
    return table_shifted(h, sat, v, delta, encoded);
}
// `effects::PostCropVignette::apply_linear`: Highlight Priority (S3) or Color Priority (S4).
fn vignette_radial_at(i: u32) -> vec2<f32> {
    let bw = max(u32(p(P_VIGNETTE_FRAME)), 1u);
    let ox = p(P_VIGNETTE_FRAME + 1u);
    let oy = p(P_VIGNETTE_FRAME + 2u);
    let fw = max(p(P_VIGNETTE_FRAME + 3u), 1.0);
    let fh = max(p(P_VIGNETTE_FRAME + 4u), 1.0);
    let x = ox + f32(i % bw);
    let y = oy + f32(i / bw);
    let nx = ((x + 0.5) / fw - 0.5) * 2.0;
    let ny = ((y + 0.5) / fh - 0.5) * 2.0;
    let power = p(P_VIGNETTE + 5u);
    let q = clamp(
        (powf(abs(nx * p(P_VIGNETTE + 3u)), power) + powf(abs(ny * p(P_VIGNETTE + 4u)), power))
            * 0.5,
        1e-6,
        1.0 - 1e-6,
    );
    let z = clamp(
        (log(q / (1.0 - q)) - p(P_VIGNETTE + 6u)) / p(P_VIGNETTE + 7u),
        -40.0,
        40.0,
    );
    return vec2(q, 1.0 / (1.0 + exp(-z)));
}
fn vignette_darkening_gain(q: f32, mask: f32) -> f32 {
    let ax = abs(p(P_VIGNETTE));
    let g_po = 1.0 - (1.0 - srgb_decode(1.0 - ax)) * (1.0 - srgb_decode(1.0 - mask));
    let g_soft = 1.0 / (1.0 + (exp2(5.0 * ax) - 1.0) * powf(q, p(P_VIGNETTE + 8u)));
    let fb = p(P_VIGNETTE + 9u);
    return g_po * (1.0 - fb) + g_soft * fb;
}
fn vignette_darkening_gain_for(rgb: vec3<f32>, q: f32, mask: f32, white: f32) -> f32 {
    var gain = vignette_darkening_gain(q, mask);
    let hl = p(P_VIGNETTE + 2u);
    if hl > 0.0 {
        let peak = max(rgb.x, max(rgb.y, rgb.z));
        let y_rel = peak / max(white, 1e-4);
        let recover = hl * clamp((y_rel - 0.18) / 0.82, 0.0, 1.0);
        gain += (1.0 - gain) * recover;
    }
    return gain;
}
fn vignette_apply_at(rgb: vec3<f32>, i: u32, white: f32) -> vec3<f32> {
    let r = vignette_radial_at(i);
    let amount = p(P_VIGNETTE);
    if amount > 0.0 {
        let opacity = srgb_decode(amount) * srgb_decode(r.y);
        return rgb + (vec3(white) - rgb) * opacity;
    }
    return rgb * vignette_darkening_gain_for(rgb, r.x, r.y, white);
}
fn profile_finish(pro: vec3<f32>, i: u32) -> vec3<f32> {
    var q = raw_saturation(pro, p(P_RAW_SATURATION));
    if V_LOOK && offset(P_LOOK) >= 0 {
        q = table_apply_sdr(table_at(P_LOOK), q, false);
    }
    if V_ENH && offset(P_ENH) >= 0 {
        q = table_apply_sdr(table_at(P_ENH), clamp(q, vec3(0.0), vec3(1.0)), true);
    }
    if V_RAW_VIBRANCE {
        let vib = offset(P_RAW_VIBRANCE);
        if vib >= 0 {
            q = raw_vibrance(q, vib);
        }
    }
    if V_RAW_HSL {
        let hsl = offset(P_RAW_HSL);
        if hsl >= 0 {
            q = raw_hsl(q, hsl, offset(P_RAW_HSL + 1u), offset(P_RAW_HSL + 2u));
        }
    }
    if V_VIGNETTE && p(P_VIGNETTE + 1u) == 2.0 {
        q = vignette_apply_at(q, i, 1.0);
    }
    q = clamp(q, vec3(0.0), vec3(1.0));
    // A print has no tone curve (`CameraProfile::finish_without_tone`).
    if p(P_PROFILE_TONE) != 0.0 {
        if V_RENDERED_TONE && p(P_RENDERED_TONE) != 0.0 {
            q = pv2012_tone_eval(q);
        } else {
            let low = min(min(q.x, q.y), q.z);
            let high = max(max(max(q.x, q.y), q.z), 0.0);
            q = rgb_tone_values(q, tone_eval(low), tone_eval(high), low, high);
        }
    }
    if V_ENH_CURVE && offset(P_ENH_CURVE) >= 0 {
        q = enhanced_curve(q);
    }
    return PRO_TO_RGB * q;
}
fn calibrate(color: vec3<f32>) -> vec3<f32> {
    let q = matrix(P_CALIBRATION) * color;
    let shadow = p(P_SHADOW_TINT);
    if shadow == 0.0 {
        return q;
    }
    let y = max(0.2126 * q.x + 0.7152 * q.y + 0.0722 * q.z, 0.0);
    let amount = abs(shadow) * y * exp(-6.0 * y);
    let direction = select(vec3(-0.331, 0.029, -0.152), vec3(0.116, -0.189, -0.002), shadow > 0.0);
    return q + amount * direction;
}
// scene_tone::global::evaluate: a curve sampled at log2 inputs `first` + k·`step`,
// linear below its first sample and constant above its last.
fn log_curve(base: i32, grid: vec3<f32>, x: f32) -> f32 {
    let first = grid.x;
    let step = grid.y;
    let n = u32(grid.z);
    let low = exp2(first);
    if x <= low {
        return x * table(base) / low;
    }
    let f = (log2(x) - first) / step;
    if f >= f32(n - 1u) {
        return table(base + i32(n) - 1);
    }
    let i = u32(f);
    let t = f - f32(i);
    return mix(table(base + i32(i)), table(base + i32(i) + 1), t);
}
// scene_tone::global::bracket on a regular grid (first, step, count).
fn grid_bracket(v: f32, grid: vec3<f32>) -> vec2<f32> {
    let f = clamp((v - grid.x) / grid.y, 0.0, grid.z - 1.0);
    let i = min(floor(f), grid.z - 2.0);
    return vec2(i, f - i);
}
// GlobalTone::white_at at Whites `whites` (`gpu_curves` layout: the rows, which carry
// the toe's removal without a black point, then the tail).
fn white_curve(whites: f32, x_in: f32) -> f32 {
    // Without a black point the curve continues linearly below `linear_below`.
    let linear_below = p(P_SCENE_KEYS + 5u);
    let below = p(P_SCENE_KEYS + 2u) == 0.0 && x_in > 0.0 && x_in < linear_below;
    let x = select(x_in, linear_below, below);
    let rows = i32(SCENE_U.z);
    let base = offset(P_SCENE_WHITE);
    let b = grid_bracket(whites, SCENE_S);
    let r0 = base + i32(b.x) * rows;
    let r1 = r0 + rows;
    let tail = base + i32(SCENE_S.z) * rows;
    let top = p(P_SCENE_KEYS);
    let top_x = exp2(top);
    var y = 0.0;
    if x <= top_x {
        let grid = vec3(top + SCENE_U.x, SCENE_U.y, SCENE_U.z);
        y = mix(log_curve(r0, grid, x), log_curve(r1, grid, x), b.y);
    } else {
        let at_top = mix(table(r0 + rows - 1), table(r1 + rows - 1), b.y);
        let r = log_curve(tail, SCENE_T, x);
        let rm = log_curve(tail, SCENE_T, top_x);
        y = at_top;
        // A curve Whites has already stretched past white stays there (global.rs).
        if rm < 1.0 && at_top < 1.0 {
            y = at_top + (1.0 - at_top) * clamp((r - rm) / (1.0 - rm), 0.0, 1.0);
        }
    }
    if below {
        y = y * x_in / linear_below;
    }
    return y;
}
// hdr_whites::gain: an HDR render's Whites gain (log2) at scene value `x`.
fn hdr_gain(x: f32) -> f32 {
    let base = offset(P_HDR);
    let n = SCENE_H.z;
    if !(x > 0.0) {
        return table(base);
    }
    let f = clamp((log2(x) - SCENE_H.x) / SCENE_H.y, 0.0, n - 1.0);
    let i = min(floor(f), n - 2.0);
    return mix(table(base + i32(i)), table(base + i32(i) + 1), f - i);
}
// GlobalTone::white_at for non-positive HDR Whites: `hdr_toe(x)` times the Whites gain
// (positive HDR Whites applies its L255 gain before `hdr_toe` in `scene_global`).
fn hdr_white(x: f32) -> f32 {
    return hdr_toe(x) * exp2(hdr_gain(x));
}
fn hdr_toe(x: f32) -> f32 {
    return select(white_curve(0.0, x), x, x >= HDR_IDENTITY_FROM);
}
// global::mask_curve: a mask's Whites (`kind` 0) at `s` on output `y`.
fn mask_row(kind: u32, row: u32, y: f32) -> f32 {
    let n = u32(SCENE_Y.z);
    let base = offset(P_SCENE_TABLES) + i32((kind * 8u + row) * n);
    return log_curve(base, SCENE_Y, y);
}
fn mask_position(slot: u32) -> f32 {
    if slot == 4u {
        return 0.0;
    }
    return MASK_VALUES[select(slot - 1u, slot, slot < 4u)];
}
fn mask_output(kind: u32, slot: u32, y: f32) -> f32 {
    if slot == 4u {
        return y;
    }
    return mask_row(kind, select(slot - 1u, slot, slot < 4u), y);
}
fn mask_curve(kind: u32, s_in: f32, y: f32) -> f32 {
    if s_in == 0.0 {
        return y;
    }
    let s = clamp(s_in, -1.0, 1.0);
    var j = 7u;
    for (var k = 0u; k < 8u; k++) {
        if s <= mask_position(k + 1u) {
            j = k;
            break;
        }
    }
    let t = (s - mask_position(j)) / (mask_position(j + 1u) - mask_position(j));
    return mix(mask_output(kind, j, y), mask_output(kind, j + 1u, y), t);
}
// GlobalTone::apply's default black on one channel: identity at and above white.
fn default_black(base: i32, y: f32) -> f32 {
    if y >= 1.0 {
        return y;
    }
    return log_curve(base, SCENE_Y, y);
}
// `scene_tone::global::apply_luma_curve`: SDR scalar gain on L255 = 0.25 R + 0.50 G + 0.25 B.
// At or above white (`l >= 1.0`), gain stays 1.0 so SDR positive-Whites overshoot does
// not darken unclipped channels by `1 / l`.
fn apply_luma_curve(q: vec3<f32>, base: i32) -> vec3<f32> {
    let l = dot(q, vec3(0.25, 0.50, 0.25));
    let gain = select(
        select(
            table(base) / exp2(SCENE_Y.x),
            log_curve(base, SCENE_Y, l) / l,
            l > 1e-12,
        ),
        1.0,
        l >= 1.0,
    );
    return min(q * gain, vec3(1.0));
}
// `scene_tone::global::apply_luma_linear_curve`: scalar gain on L255 over a uniform [0, 1]
// LUT of 129 samples (`Y_SAMPLES`), used by SDR negative Whites.
fn apply_luma_linear_curve(q: vec3<f32>, base: i32) -> vec3<f32> {
    let l = dot(q, vec3(0.25, 0.50, 0.25));
    let gain = select(
        table(base + 1) * 128.0,
        lut(base, 128u, l) / l,
        l > 1e-12,
    );
    return min(q * gain, vec3(1.0));
}
// A print's curve as the CPU prepared it (print::PrintCurve::gpu, `P_SCENE_PRINT`).
struct PrintCurve {
    black: f32,
    toe_end: f32,
    pivot: f32,
    lift: f32,
    knee: f32,
    curvature: f32,
}
// print::PrintCurve::apply on one non-negative value: the toe to the paper black, the
// upper lift between the pivot and 1, then the shoulder from the knee.
fn print_curve(x: f32, c: PrintCurve) -> f32 {
    let u = max(1.0 - x / c.toe_end, 0.0);
    var y = x + c.black * u * u * u;
    if y > c.pivot && y < 1.0 {
        let d = y - c.pivot;
        let e = 1.0 - y;
        y = y + c.lift * d * d * e * e;
    }
    if y <= c.knee || c.curvature == 0.0 {
        return y;
    }
    return c.knee + 1.0 / (1.0 / (y - c.knee) + c.curvature);
}
// print::PrintCurve::render (`P_SCENE_PRINT`) on non-negative values: the curve DNG
// RGBTone fashion, and above white towards neutral white keyed on the brightest
// channel before the curve; without a print (knee 0), `q` as it is.
fn print_render(q: vec3<f32>) -> vec3<f32> {
    let c = PrintCurve(
        p(P_SCENE_PRINT),
        p(P_SCENE_PRINT + 1u),
        p(P_SCENE_PRINT + 2u),
        p(P_SCENE_PRINT + 3u),
        p(P_SCENE_PRINT + 4u),
        p(P_SCENE_PRINT + 5u),
    );
    if c.knee == 0.0 {
        return q;
    }
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    let a = print_curve(lo, c);
    let b = print_curve(hi, c);
    var toned = vec3(a);
    if hi - lo > 1e-12 {
        toned = a + (b - a) * (q - lo) / (hi - lo);
    }
    if !(hi > 1.0) {
        return toned;
    }
    return toned + (vec3(b) - toned) * (1.0 - 1.0 / (hi * hi));
}
// GlobalTone::apply: the white curve (RGBTone, with SDR negative Whites as an L255
// scalar gain after the default curve), then the default black (per channel) and Blacks
// (L255 scalar gain when GlobalTone::blacks_is_luma sets P_SCENE_KEYS + 4, else per
// channel). When `use_shadow_black` is false, matches CPU `GlobalTone::apply` (ignoring
// mask Shadows' dark-key shift).
fn scene_global_inner(q_in: vec3<f32>, use_shadow_black: bool) -> vec3<f32> {
    let whites = p(P_SCENE_KEYS + 3u);
    let neg_whites = offset(P_SCENE_NEG_WHITES);
    let q_raw = print_render(max(q_in, vec3(0.0)));
    // Positive Whites in HDR: scalar gain keyed on L255 applied before the default black toe.
    // Guard with `if` rather than `select` so SDR passes (`P_HDR == -1`) and non-positive
    // HDR Whites never call `hdr_gain`.
    let lum_gain = V_HDR && whites > 0.0;
    var q = q_raw;
    if lum_gain {
        q = q_raw * exp2(hdr_gain(dot(q_raw, vec3(0.25, 0.50, 0.25))));
    }
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    var ya: f32;
    var yb: f32;
    if lum_gain {
        ya = hdr_toe(lo);
        yb = hdr_toe(hi);
    } else if V_HDR {
        ya = hdr_white(lo);
        yb = hdr_white(hi);
    } else if neg_whites >= 0 {
        ya = white_curve(0.0, lo);
        yb = white_curve(0.0, hi);
    } else {
        ya = white_curve(whites, lo);
        yb = white_curve(whites, hi);
    }
    var out = vec3(ya);
    if hi - lo > 1e-12 {
        out = ya + (yb - ya) * (q - lo) / (hi - lo);
    }
    if !V_HDR && neg_whites >= 0 {
        out = apply_luma_linear_curve(out, neg_whites);
    }
    let black = offset(P_SCENE_DEFAULT_BLACK);
    let shadow_black = offset(P_SCENE_SHADOW_BLACK);
    if use_shadow_black && shadow_black >= 0 && (V_MASKS && masked) && delta[L_SHADOWS] != 0.0 {
        // One row for each tenth of the total Shadows from -1 to 1 (`SHADOW_BLACK_ROWS`).
        let f = (clamp(p(P_SCENE_SHADOW_BLACK + 1u) + delta[L_SHADOWS], -1.0, 1.0) + 1.0) * 10.0;
        let i = min(i32(f), 19);
        let a = shadow_black + i * i32(SCENE_Y.z);
        let b = a + i32(SCENE_Y.z);
        out = mix(vec3(default_black(a, out.x), default_black(a, out.y), default_black(a, out.z)),
                  vec3(default_black(b, out.x), default_black(b, out.y), default_black(b, out.z)), f - f32(i));
    } else if black >= 0 {
        out = vec3(default_black(black, out.x), default_black(black, out.y), default_black(black, out.z));
    }
    let blacks = offset(P_SCENE_BLACKS);
    if blacks >= 0 {
        let blacks_luma = p(P_SCENE_KEYS + 4u) != 0.0;
        if blacks_luma {
            out = apply_luma_curve(out, blacks);
        } else {
            let curved = vec3(log_curve(blacks, SCENE_Y, out.x), log_curve(blacks, SCENE_Y, out.y), log_curve(blacks, SCENE_Y, out.z));
            // In HDR, Blacks leaves values above white alone (`GlobalTone::apply`).
            if V_HDR {
                out = select(curved, out, out >= vec3(1.0));
            } else {
                out = curved;
            }
        }
    }
    return out;
}
fn scene_global(q_in: vec3<f32>) -> vec3<f32> {
    return scene_global_inner(q_in, true);
}
// GlobalTone::apply_at: a mask's Whites (RGBTone) after the global curves.
// A mask's Blacks runs later in the color stage (`local_blacks_sdr`).
fn scene_mask(q_in: vec3<f32>, whites: f32) -> vec3<f32> {
    var out = q_in;
    if whites != 0.0 {
        let q = max(q_in, vec3(0.0));
        let lo = min(min(q.x, q.y), q.z);
        let hi = max(max(q.x, q.y), q.z);
        let ya = mask_curve(0u, whites, lo);
        let yb = mask_curve(0u, whites, hi);
        out = vec3(ya);
        if hi - lo > 1e-12 {
            out = ya + (yb - ya) * (q - lo) / (hi - lo);
        }
    }
    return out;
}
// masks::local::blacks_slope: affine slope `k(s)` for Camera Raw 19.0.1's Mask Blacks.
fn local_blacks_slope(s: f32) -> f32 {
    let a = abs(s);
    if a == 0.0 {
        return 1.0;
    }
    var b: f32;
    if a <= 1.0 {
        b = 0.368414 * a - 0.093429 * a * a;
    } else {
        let t = min(a - 1.0, 1.0);
        let base = 0.274985 + 0.184296 * t - 0.046794 * t * t;
        if a <= 2.0 {
            b = base;
        } else {
            let extra = a - 2.0;
            let room = 0.85 - base;
            b = base + room * (1.0 - exp(-0.0907 * extra / room));
        }
    }
    let kp = 1.0 - b;
    return select(1.0 / kp, kp, s > 0.0);
}
// masks::local::blacks_sdr: Camera Raw 19.0.1's SDR Mask Blacks per channel in linear ProPhoto RGB.
fn local_blacks_sdr(s: f32, rgb: vec3<f32>) -> vec3<f32> {
    if s == 0.0 {
        return rgb;
    }
    let k = local_blacks_slope(s);
    let pro = RGB_TO_PRO * rgb;
    let out = vec3(
        srgb_decode(max(1.0 + k * (srgb_encode(max(pro.x, 0.0)) - 1.0), 0.0)),
        srgb_decode(max(1.0 + k * (srgb_encode(max(pro.y, 0.0)) - 1.0), 0.0)),
        srgb_decode(max(1.0 + k * (srgb_encode(max(pro.z, 0.0)) - 1.0), 0.0)),
    );
    return PRO_TO_RGB * out;
}
// local_tone::LocalToneMap::gain
fn local_curve(i: u32, base: f32) -> f32 {
    let t = offset(i);
    if t < 0 {
        return 0.0;
    }
    let lo = p(i + 1u);
    let hi = p(i + 2u);
    let f = clamp((base - lo) / (hi - lo) * 48.0 - 0.5, 0.0, 47.0);
    let j = min(u32(f), 46u);
    let a = table(t + i32(j));
    return a + (table(t + i32(j) + 1) - a) * (f - f32(j));
}
// Slider position `k` of the 7 around a measured family, with 0 inserted at index 3,
// and its table index (-1 for the identity).
fn slider_point(values: i32, k: u32) -> f32 {
    if k == 3u {
        return 0.0;
    }
    return table(values + i32(select(k - 1u, k, k < 3u)));
}
fn slider_table(k: u32) -> i32 {
    if k == 3u {
        return -1;
    }
    return i32(select(k - 1u, k, k < 3u));
}
// The bracketing pair of measured positions for slider `s` and the weight between.
fn bracket(values: i32, s: f32) -> vec2<f32> {
    var j = 5u;
    for (var k = 0u; k < 6u; k++) {
        if s <= slider_point(values, k + 1u) {
            j = k;
            break;
        }
    }
    let s0 = slider_point(values, j);
    let s1 = slider_point(values, j + 1u);
    return vec2(f32(j), (s - s0) / (s1 - s0));
}
// basic_tone::slider over a 6 × 64 table at `t`, with positions at `values`.
fn measured(t: i32, values: i32, s_in: f32, x: f32) -> f32 {
    if s_in == 0.0 {
        return x;
    }
    let s = clamp(s_in, -1.0, 1.0);
    let b = bracket(values, s);
    let j = u32(b.x);
    let f = clamp(x * 64.0 - 0.5, -0.5, 63.5);
    let i = clamp(i32(floor(f)), 0, 62);
    var y = vec2(x);
    for (var k = 0u; k < 2u; k++) {
        let row = slider_table(j + k);
        if row >= 0 {
            let a = table(t + row * 64 + i);
            y[k] = clamp(a + (table(t + row * 64 + i + 1) - a) * (f - f32(i)), 0.0, 1.0);
        }
    }
    return y.x + (y.y - y.x) * b.y;
}
// masks::local::tone's curve: Contrast at the pixel's local slider value (layout:
// `basic_tone::gpu_tables`).
fn local_tone_curve(x_in: f32) -> f32 {
    let t = offset(P_LOCAL_TONE);
    let x = x_in;
    let pivot = p(P_LOCAL_PIVOT);
    return contrast_at(t + 6, table(t + 390), pivot, t, delta[L_CONTRAST], x);
}
// basic_tone::contrast_at: the chart's Contrast table at `t` (pivoting at `chart`)
// moved to `pivot` by a power warp of gamma-2.2 encoded values.
fn contrast_at(t: i32, chart: f32, pivot: f32, values: i32, s: f32, x: f32) -> f32 {
    if s == 0.0 {
        return x;
    }
    let k = log(gamma22(chart)) / log(gamma22(pivot));
    let y = measured(t, values, s, from_gamma22(powf(gamma22(x), k)));
    return from_gamma22(powf(gamma22(y), 1.0 / k));
}
fn gamma22(v: f32) -> f32 {
    return powf(srgb_decode(clamp(v, 0.0, 1.0)), 1.0 / 2.2);
}
fn from_gamma22(w: f32) -> f32 {
    return srgb_encode(powf(clamp(w, 0.0, 1.0), 2.2));
}
// `local_tone_rule::ramp`: how much of a slider's fraction applies when the other
// slider is `ratio` of it.
fn pair_ramp(ratio: f32, same: bool) -> f32 {
    let r = clamp(ratio, 0.0, 1.0);
    if same {
        return powf(r, PAIR_SAME_POWER);
    }
    return (1.0 - exp(-PAIR_OPPOSITE_RATE * r)) / (1.0 - exp(-PAIR_OPPOSITE_RATE));
}
// `hdr_highlights::HdrHighlights::start`: the own level positive Highlights fades in
// from, a stop under the knee.
fn hdr_highlights_start() -> f32 {
    return p(P_HDR_HIGHLIGHTS + 2u) - 1.0;
}
// `hdr_highlights::HdrHighlights::lift`: the saturated lift at own level `own`.
fn hdr_highlights_lift(own: f32, s: f32, unit: f32, w: f32) -> f32 {
    let room = max(p(P_HDR_HIGHLIGHTS + 1u) - own, 0.0);
    if room < 1e-4 {
        return 0.0;
    }
    let se = powf(s, 1.0 - (1.0 - HL_GAMMA) * w);
    return room * tanh(min(se * HL_BOOST * unit / room, HL_TANH_LIMIT));
}
// `hdr_highlights::HdrHighlights::change`: what an HDR master's positive Highlights `s_in`
// adds to the rule's lift `s·unit` at own level `own`: from the knee up the saturated
// lift; under it the rule's lift held softly under the knee's level, over the fade
// raised to the saturated lift where that is higher.
fn hdr_highlights(own: f32, s_in: f32, unit: f32) -> f32 {
    if p(P_HDR_HIGHLIGHTS) == 0.0 || s_in <= 0.0 || unit <= 0.0 {
        return 0.0;
    }
    let s = min(s_in, 1.0);
    let rule = s * unit;
    let knee = p(P_HDR_HIGHLIGHTS + 2u);
    if own >= knee {
        return hdr_highlights_lift(own, s, unit, 1.0) - rule;
    }
    let start = hdr_highlights_start();
    if own <= start && rule <= HL_RULE_KEPT * (knee - own) {
        return 0.0;
    }
    let room = knee + hdr_highlights_lift(knee, s, unit, 1.0) - own;
    let x = min(rule / room, 100.0);
    var held = rule;
    if x > HL_RULE_KEPT {
        let x2 = x * x;
        let x4 = x2 * x2;
        let x8 = x4 * x4;
        held = room * x / powf(1.0 + x8 * x8, 0.0625);
    }
    if own <= start {
        return held - rule;
    }
    let t = min(own - start, 1.0);
    let w = t * t * (3.0 - 2.0 * t);
    let raised = max(hdr_highlights_lift(own, s, unit, w), held);
    return held + w * (raised - held) - rule;
}
fn local_gain(pos: vec2<f32>, clarity_lum: f32, clarity_lum_hp: f32) -> f32 {
    let w = u32(p(P_LOCAL_SIZE));
    let h = u32(p(P_LOCAL_SIZE + 1u));
    let fx = clamp((pos.x + 0.5) * p(P_LOCAL_SCALE) - 0.5, 0.0, f32(w - 1u));
    let fy = clamp((pos.y + 0.5) * p(P_LOCAL_SCALE + 1u) - 0.5, 0.0, f32(h - 1u));
    let ix = u32(fx);
    let iy = u32(fy);
    let jx = min(ix + 1u, w - 1u);
    let jy = min(iy + 1u, h - 1u);
    let tx = fx - f32(ix);
    let ty = fy - f32(iy);
    // `LocalToneMap::base`: per-corner local linear guided upsampling (`a·l + b`,
    // `a ∈ [0, 1]`) with `LAPLACIAN_SIGMA` remapping, blended bilinearly by spatial
    // weight on the same pre-mask basis as the map.
    let logs_base = u32(offset(P_LOCAL_A));
    let guided_off = offset(P_LOCAL_A + 1u);
    let own_unvig = log2(min(max(clarity_lum, LOCAL_FLOOR), 1e12));
    var own = own_unvig;
    if V_VIGNETTE && clarity_lum_hp != clarity_lum {
        own = log2(min(max(clarity_lum_hp, LOCAL_FLOOR), 1e12));
    }
    var base = own_unvig;
    if guided_off >= 0 {
        let g_base = u32(guided_off);
        let b_indices = vec4(iy * w + ix, iy * w + jx, jy * w + ix, jy * w + jx);
        let b_spatial = vec4((1.0 - tx) * (1.0 - ty), tx * (1.0 - ty), (1.0 - tx) * ty, tx * ty);
        var sum = 0.0;
        for (var k = 0u; k < 4u; k++) {
            let off4 = g_base + b_indices[k] * 4u;
            let lap_hat = grid[off4] * own_unvig + grid[off4 + 1u];
            let off = grid[off4 + 2u] * own_unvig + grid[off4 + 3u];
            sum += b_spatial[k] * (own_unvig + exp(-0.5 * off * off) * (lap_hat - own_unvig));
        }
        base = sum;
    }
    // Positive Clarity (`clarity_rule.rs`); negative Clarity runs after `scene_global`
    // via `post_neg_clarity` on toned L255.
    var clarity = 0.0;
    if V_CLARITY {
        var cbase = base;
        let cm = offset(P_CLARITY_MAP);
        if cm >= 0 {
            // `LocalToneMap::clarity_base`: bilinear-remapped full-depth (`1×1`) base.
            let l_top = grid[logs_base + iy * w + ix] * (1.0 - tx) + grid[logs_base + iy * w + jx] * tx;
            let l_bot = grid[logs_base + jy * w + ix] * (1.0 - tx) + grid[logs_base + jy * w + jx] * tx;
            let b_logs = l_top * (1.0 - ty) + l_bot * ty;
            let c_off = (own_unvig - b_logs) / LAPLACIAN_SIGMA;
            let g = u32(cm);
            let c_top = grid[g + iy * w + ix] * (1.0 - tx) + grid[g + iy * w + jx] * tx;
            let c_bot = grid[g + jy * w + ix] * (1.0 - tx) + grid[g + jy * w + jx] * tx;
            let clap = c_top * (1.0 - ty) + c_bot * ty;
            cbase = own_unvig + exp(-0.5 * c_off * c_off) * (clap - own_unvig);
        }
        clarity += local_curve(P_CLARITY_BASE, cbase) + local_curve(P_CLARITY_PIX, own);
        if V_VIGNETTE {
            let dvig = own - own_unvig;
            let cl = p(P_CLARITY_SLIDER);
            if dvig != 0.0 && cl != 0.0 {
                if cl < 0.0 {
                    let d = dvig / 2.1;
                    clarity += 0.89 * clamp(cl, -1.0, 0.0) * dvig * exp(-0.5 * d * d);
                } else {
                    let cp_off = offset(P_CLARITY_PIX);
                    if cp_off >= 0 && table(cp_off) == 0.0 && table(cp_off + 47) == 0.0 {
                        clarity += 2.0 * clamp(cl, 0.0, 1.0) * dvig;
                    }
                }
            }
        }
    }
    if (V_MASKS && masked) && (delta[L_SHADOWS] != 0.0 || delta[L_HIGHLIGHTS] != 0.0) {
        let s = p(P_GLOBAL_SH) + delta[L_SHADOWS];
        let h = p(P_GLOBAL_SH + 1u) + delta[L_HIGHLIGHTS];
        // Shadows and Highlights follow the photo's global rule (`local_tone_rule`),
        // scaled by the slider: the curves of Shadows +100, Highlights −100, Shadows
        // −100 and Highlights +100.
        // With both set, each curve is blended toward a uniform gain at its extreme
        // (`local_tone_rule::Pair::at`): its fraction for the sliders' signs, ramped in
        // over the other slider's share of it.
        var blend = vec4(0.0);
        var pair_shift = 0.0;
        if s != 0.0 && h != 0.0 {
            let same = (s > 0.0) == (h > 0.0);
            let c = select(select(3u, 1u, h < 0.0), select(2u, 0u, h > 0.0), s > 0.0);
            let a = min(abs(s), 1.0);
            let b = min(abs(h), 1.0);
            let lo = min(a, b);
            let hi = max(a, b);
            blend = vec4(
                p(P_PAIR + 4u + 2u * c) * pair_ramp(b / a, same),
                p(P_PAIR + select(2u, 0u, s > 0.0)),
                p(P_PAIR + 5u + 2u * c) * pair_ramp(a / b, same),
                p(P_PAIR + select(1u, 3u, h > 0.0)),
            );
            pair_shift = p(P_PAIR + 12u + c) * lo * pair_ramp(lo / hi, same);
        }
        var sg = 0.0;
        if s > 0.0 && offset(P_RULE) >= 0 {
            let g = local_curve(P_RULE, base);
            let pg = local_curve(P_RULE_PIX, own);
            sg = (g + blend.x * (blend.y - g) + pg) * min(s, 1.0);
        } else if s < 0.0 && offset(P_RULE + 6u) >= 0 {
            let g = local_curve(P_RULE + 6u, base);
            let pg = local_curve(P_RULE_PIX + 6u, own);
            sg = (g + blend.x * (blend.y - g) + pg) * min(-s, 1.0);
        }
        var hg = 0.0;
        if h < 0.0 && offset(P_RULE + 3u) >= 0 {
            let g = local_curve(P_RULE + 3u, base);
            let pg = local_curve(P_RULE_PIX + 3u, own);
            hg = (g + blend.z * (blend.w - g) + pg) * min(-h, 1.0);
        } else if h > 0.0 && offset(P_RULE + 9u) >= 0 {
            let g = local_curve(P_RULE + 9u, base);
            let pg = local_curve(P_RULE_PIX + 9u, own);
            let unit = g + blend.z * (blend.w - g) + pg;
            hg = unit * min(h, 1.0) + hdr_highlights(own, h, unit);
        }
        return exp2(sg + hg + pair_shift + clarity);
    }
    let sg = local_curve(P_SHADOWS, base);
    var hg = local_curve(P_HIGHLIGHTS, base);
    let highlights = p(P_GLOBAL_SH + 1u);
    if V_HDR && highlights > 0.0 && p(P_HDR_HIGHLIGHTS) != 0.0 {
        // `LocalToneMap::hdr_change`, on the rule's Highlights +100 curves.
        let unit = local_curve(P_RULE + 9u, base) + local_curve(P_RULE_PIX + 9u, own);
        hg += hdr_highlights(own, highlights, unit);
    }
    let pg = local_curve(P_PIX, own);
    return exp2(sg + hg + pg + clarity);
}
// scene_tone::haze: the fraction of the haze positive Dehaze `s` removes.
fn haze_omega(s_in: f32) -> f32 {
    let s = clamp(s_in, 0.0, 1.0);
    if s <= 0.2 {
        return 1.15 * s;
    }
    if s <= 0.5 {
        return 0.23 + (0.46 - 0.23) * (s - 0.2) / 0.3;
    }
    return 0.46 + (0.88 - 0.46) * (s - 0.5) / 0.5;
}
fn haze_omega_rendered(s_in: f32) -> f32 {
    let s = clamp(s_in, 0.0, 1.0);
    if s <= 0.25 {
        return 0.26 * s / 0.25;
    }
    if s <= 0.50 {
        return 0.26 + (0.50 - 0.26) * (s - 0.25) / 0.25;
    }
    if s <= 0.75 {
        return 0.50 + (0.72 - 0.50) * (s - 0.50) / 0.25;
    }
    return 0.72 + (0.88 - 0.72) * (s - 0.75) / 0.25;
}
// scene_tone::haze: positive Dehaze fraction for HDR masters, extending past +100.
fn haze_omega_hdr(s: f32) -> f32 {
    if s <= 1.0 {
        return haze_omega(s);
    }
    return 0.88 + (0.88 - 0.46) / (1.0 - 0.5) * (s - 1.0);
}
fn haze_neg_strength_rendered(mag_in: f32) -> f32 {
    let s = clamp(mag_in, 0.0, 1.0);
    if s <= 0.25 {
        return 0.55 * s / 0.25;
    }
    if s <= 0.50 {
        return 0.55 + (1.45 - 0.55) * (s - 0.25) / 0.25;
    }
    if s <= 0.75 {
        return 1.45 + (3.00 - 1.45) * (s - 0.50) / 0.25;
    }
    return 3.00 + (6.50 - 3.00) * (s - 0.75) / 0.25;
}
fn haze_dark_weight(y: f32) -> f32 {
    let u = clamp((y - 0.0005) / (0.003 - 0.0005), 0.0, 1.0);
    return u * u * (3.0 - 2.0 * u);
}
fn haze_grid_sample(base: i32, w: u32, ix: u32, iy: u32, jx: u32, jy: u32, tx: f32, ty: f32) -> f32 {
    let top = table(base + i32(iy * w + ix)) * (1.0 - tx) + table(base + i32(iy * w + jx)) * tx;
    let bottom = table(base + i32(jy * w + ix)) * (1.0 - tx) + table(base + i32(jy * w + jx)) * tx;
    return top * (1.0 - ty) + bottom * ty;
}
fn haze_density(pos: vec2<f32>, y_rel: f32) -> f32 {
    let base = offset(P_HAZE);
    let w = u32(p(P_HAZE + 1u));
    let h = u32(p(P_HAZE + 2u));
    let fx = clamp((pos.x + 0.5) * p(P_HAZE + 3u) - 0.5, 0.0, f32(w - 1u));
    let fy = clamp((pos.y + 0.5) * p(P_HAZE + 4u) - 0.5, 0.0, f32(h - 1u));
    let ix = u32(fx);
    let iy = u32(fy);
    let jx = min(ix + 1u, w - 1u);
    let jy = min(iy + 1u, h - 1u);
    let tx = fx - f32(ix);
    let ty = fy - f32(iy);
    let first = haze_grid_sample(base, w, ix, iy, jx, jy, tx, ty);
    if p(P_HAZE_RENDERED) != 0.0 {
        let second = haze_grid_sample(base + i32(w * h), w, ix, iy, jx, jy, tx, ty);
        return clamp(first * clamp(y_rel, 0.0, 2.0) + second, 0.0, 1.0);
    }
    return first;
}
// Dehazing::apply: the photo's haze removed at Dehaze `s` > 0.
fn dehaze_positive(pro: vec3<f32>, s: f32, pos: vec2<f32>, tone_gain: f32) -> vec3<f32> {
    if offset(P_HAZE) < 0 {
        return pro;
    }
    var gain = tone_gain;
    if (V_MASKS && masked) { gain *= exp2(delta[L_EXPOSURE]); }
    let air = max(vec3(p(P_HAZE_AIR), p(P_HAZE_AIR + 1u), p(P_HAZE_AIR + 2u)) * gain, vec3(1e-9));
    let lw = vec3(0.2880402, 0.7118741, 0.0000857);
    let y = max(dot(pro, lw), 0.0);
    let y_rel = select(0.0, y / max(dot(air, lw), 1e-9), p(P_HAZE_RENDERED) != 0.0);
    let density = haze_density(pos, y_rel);
    let pixel_dc = max(min(min(pro.x / air.x, pro.y / air.y), pro.z / air.z), 0.0);
    let d = min(density, pixel_dc) * haze_dark_weight(y);
    let omega = select(
        select(haze_omega(s), haze_omega_hdr(s), V_HDR),
        haze_omega_rendered(s),
        p(P_HAZE_RENDERED) != 0.0,
    );
    let drop = min(omega * d, 1.0 - 0.28);
    let t = 1.0 - drop;
    let j = (pro - drop * air) / t;
    // haze.rs: no channel below half the color scaled by the luminance's change.
    let ratio = max(dot(j, lw), 0.0) / max(y, 1e-9);
    return max(j, 0.5 * pro * ratio);
}
// Dehazing::apply_negative: atmospheric haze added at Dehaze `s` < 0.
fn dehaze_negative(pro: vec3<f32>, s: f32, pos: vec2<f32>, tone_gain: f32) -> vec3<f32> {
    if offset(P_HAZE) < 0 {
        return pro;
    }
    var gain = tone_gain;
    if (V_MASKS && masked) { gain *= exp2(delta[L_EXPOSURE]); }
    let air = vec3(p(P_HAZE_AIR), p(P_HAZE_AIR + 1u), p(P_HAZE_AIR + 2u)) * gain;
    let lw = vec3(0.2880402, 0.7118741, 0.0000857);
    let y = max(dot(pro, lw), 0.0);
    let ya = max(dot(air, lw), 1e-9);
    let y_rel = y / ya;
    let density = haze_density(pos, y_rel);
    let d_local = min(density, y_rel) * haze_dark_weight(y);
    if p(P_HAZE_RENDERED) != 0.0 {
        let t = 1.0 / (1.0 + haze_neg_strength_rendered(min(-s, 1.0)) * d_local);
        return t * pro + (1.0 - t) * air;
    }
    let m = -s;
    let vf_u = clamp((0.25 - d_local) / (0.25 - 0.10), 0.0, 1.0);
    let vf_w = vf_u * vf_u * (3.0 - 2.0 * vf_u);
    let d = min(d_local + p(P_HAZE + 5u) * vf_w, 1.0);
    let t100 = powf(max(1.0 - 0.86 * d, 0.0), 4.7);
    let ac_v = max(air, vec3(0.0));
    let i100 = t100 * pro + (1.0 - t100) * ac_v;
    if abs(m - 1.0) < 1e-6 {
        return i100;
    }
    let t_lin = powf(t100, m);
    var out = vec3<f32>(0.0);
    for (var c = 0u; c < 3u; c += 1u) {
        let pc = pro[c];
        let ac = ac_v[c];
        let base = max(pc, 0.0);
        let neg = min(pc, 0.0);
        let i100_pos = t100 * base + (1.0 - t100) * ac;
        let eps = max(1e-5 * ac, 1e-9);
        let pos = max(powf(base + eps, 1.0 - m) * powf(i100_pos + eps, m) - eps, 0.0);
        let v = select(max(pos, ac), min(pos, ac), base < ac);
        out[c] = v + neg * t_lin;
    }
    return out;
}
fn level(v: f32) -> f32 {
    let bp = p(P_LEVELS);
    let wp = p(P_LEVELS + 1u);
    let midtone = p(P_LEVELS + 2u);
    var x = clamp((v - bp) / (wp - bp), 0.0, 1.0);
    if midtone != 1.0 {
        x = powf(x, 1.0 / midtone);
    }
    // Contrast is a measured curve on this path: the S-curve has power 1.
    let low = x;
    return low / max(low + (1.0 - x), 1e-8);
}
// curve::apply_master's Refine Saturation below 100 keeps the color's channel
// differences from before the point curve, with Photoshop luma (`0.30 R + 0.59 G + 0.11 B`)
// from the per-channel curved color.
fn refine_saturation(input: vec3<f32>, curved: vec3<f32>, per_channel: vec3<f32>, amount_in: f32) -> vec3<f32> {
    let amount = clamp(amount_in, 0.0, 1.0);
    if amount >= 1.0 {
        return curved;
    }
    let luma = vec3(0.30, 0.59, 0.11);
    let goal = dot(per_channel, luma);
    let offset = input - vec3(dot(input, luma));
    let high = max(max(max(offset.x, offset.y), offset.z), 0.0);
    let low = min(min(min(offset.x, offset.y), offset.z), 0.0);
    var scale = 1.0;
    if high > 1e-6 {
        scale = min(scale, (1.0 - goal) / high);
    }
    if low < -1e-6 {
        scale = min(scale, goal / -low);
    }
    let kept = goal + offset * max(scale, 0.0);
    return kept + (curved - kept) * amount;
}
// hdr_curve::apply_master's Refine Saturation without its bound at white.
fn refine_saturation_hdr(input: vec3<f32>, curved: vec3<f32>, per_channel: vec3<f32>) -> vec3<f32> {
    let amount = clamp(p(P_REFINE_SATURATION), 0.0, 1.0);
    if amount >= 1.0 {
        return curved;
    }
    let luma = vec3(0.30, 0.59, 0.11);
    let goal = dot(per_channel, luma);
    let offset = input - vec3(dot(input, luma));
    let low = min(min(min(offset.x, offset.y), offset.z), 0.0);
    var scale = 1.0;
    if low < -1e-6 {
        scale = min(scale, goal / -low);
    }
    let kept = goal + offset * max(scale, 0.0);
    return kept + (curved - kept) * amount;
}
// curve::apply_master's C1-smooth hue-preserving curve operator in SDR, used for both
// global Contrast (`P_BASIC`, 1024 samples) and the master tone curve (`P_MASTER`, 4096).
fn smooth_curve_sdr(q: vec3<f32>, table_base: i32, size: u32) -> vec3<f32> {
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    let diff = hi - lo;
    if diff <= 1e-8 {
        return vec3(clamp(lut(table_base, size, lo), 0.0, 1.0));
    }
    let mid = clamp(q.x + q.y + q.z - lo - hi, lo, hi);
    let h = (mid - lo) / diff;
    let u = 0.5 * h * (1.0 - h);
    let fa = lut(table_base, size, lo + u * (hi - mid));
    let fb = lut(table_base, size, hi - u * (mid - lo));
    let span = (fb - fa) / (1.0 - u);
    let a = clamp(fa - span * u * (1.0 - h), 0.0, 1.0);
    let b = clamp(fb + span * u * h, 0.0, 1.0);
    return a + (b - a) * ((q - lo) / diff);
}
// curve::apply_master's C1-smooth hue-preserving curve operator for local mask Contrast.
fn smooth_local_contrast_sdr(q: vec3<f32>) -> vec3<f32> {
    let lo = min(min(q.x, q.y), q.z);
    let hi = max(max(q.x, q.y), q.z);
    let diff = hi - lo;
    if diff <= 1e-8 {
        return vec3(clamp(local_tone_curve(lo), 0.0, 1.0));
    }
    let mid = clamp(q.x + q.y + q.z - lo - hi, lo, hi);
    let h = (mid - lo) / diff;
    let u = 0.5 * h * (1.0 - h);
    let fa = local_tone_curve(lo + u * (hi - mid));
    let fb = local_tone_curve(hi - u * (mid - lo));
    let span = (fb - fa) / (1.0 - u);
    let a = clamp(fa - span * u * (1.0 - h), 0.0, 1.0);
    let b = clamp(fb + span * u * h, 0.0, 1.0);
    return a + (b - a) * ((q - lo) / diff);
}
fn reference_curves(rgb: vec3<f32>) -> vec3<f32> {
    let pro = RGB_TO_PRO * rgb;
    let basic = offset(P_BASIC);
    let mask_contrast = (V_MASKS && masked) && delta[L_CONTRAST] != 0.0;
    let has_levels = V_CURVES && (p(P_LEVELS) != 0.0 || p(P_LEVELS + 1u) != 1.0 || p(P_LEVELS + 2u) != 1.0);
    let parametric = offset(P_PARAMETRIC_LUT);
    let master = offset(P_MASTER);
    let ch0 = offset(P_CHANNELS);
    let ch1 = offset(P_CHANNELS + 1u);
    let ch2 = offset(P_CHANNELS + 2u);
    if basic < 0 && !mask_contrast
        && (!V_CURVES || (!has_levels && parametric < 0 && master < 0 && ch0 < 0 && ch1 < 0 && ch2 < 0)) {
        return PRO_TO_RGB * clamp(pro, vec3(0.0), vec3(1.0));
    }
    var q = vec3(
        srgb_encode(clamp(pro.x, 0.0, 1.0)),
        srgb_encode(clamp(pro.y, 0.0, 1.0)),
        srgb_encode(clamp(pro.z, 0.0, 1.0)),
    );
    if basic >= 0 {
        q = smooth_curve_sdr(clamp(q, vec3(0.0), vec3(1.0)), basic, 1024u);
    }
    if mask_contrast {
        q = smooth_local_contrast_sdr(clamp(q, vec3(0.0), vec3(1.0)));
    }
    if V_CURVES {
        if has_levels {
            q = vec3(level(q.x), level(q.y), level(q.z));
        }
        if parametric >= 0 {
            let lo = min(min(q.x, q.y), q.z);
            let hi = max(max(max(q.x, q.y), q.z), 0.0);
            q = rgb_tone_values(q, lut(parametric, 1024u, lo), lut(parametric, 1024u, hi), lo, hi);
        }
        var m = q;
        if master >= 0 {
            m = smooth_curve_sdr(q, master, 4096u);
            if p(P_REFINE_SATURATION) < 1.0 {
                let per = vec3(
                    clamp(lut(master, 4096u, q.x), 0.0, 1.0),
                    clamp(lut(master, 4096u, q.y), 0.0, 1.0),
                    clamp(lut(master, 4096u, q.z), 0.0, 1.0),
                );
                m = refine_saturation(q, m, per, p(P_REFINE_SATURATION));
            }
        }
        var c0 = m.x;
        if ch0 >= 0 {
            c0 = lut(ch0, 4096u, m.x);
        }
        var c1 = m.y;
        if ch1 >= 0 {
            c1 = lut(ch1, 4096u, m.y);
        }
        var c2 = m.z;
        if ch2 >= 0 {
            c2 = lut(ch2, 4096u, m.z);
        }
        q = vec3(c0, c1, c2);
    }
    let channels = vec3(srgb_decode(q.x), srgb_decode(q.y), srgb_decode(q.z));
    return PRO_TO_RGB * channels;
}
// color_mixer::ColorMixer (36 hues × 6 saturations × 6 values).
fn mixer(rgb: vec3<f32>, base: i32) -> vec3<f32> {
    let q = max(RGB_TO_PRO * rgb, vec3(0.0));
    let max_v = max(max(max(q.x, q.y), q.z), 0.0);
    let min_v = min(min(q.x, q.y), q.z);
    if max_v <= 1e-6 {
        return rgb;
    }
    let d = max_v - min_v;
    let h = hue_of(q, max_v, d);
    let s = d / max_v;
    let fh = rem_euclid(h, 1.0) * 36.0 - 0.5;
    let fs = clamp(sqrt(clamp(s, 0.0, 1.0)) * 6.0 - 0.5, 0.0, 5.0);
    let fv = clamp(powf(clamp(max_v, 0.0, 1.0), 0.45) * 6.0 - 0.5, 0.0, 5.0);
    let h0 = floor(fh);
    let th = fh - h0;
    let ts = fract(fs);
    let tv = fract(fv);
    let s0 = u32(fs);
    let v0 = u32(fv);
    let s1 = min(s0 + 1u, 5u);
    let v1 = min(v0 + 1u, 5u);
    var delta = vec3(0.0);
    for (var dh = 0; dh < 2; dh++) {
        let hi = u32(rem_euclid(h0 + f32(dh), 36.0));
        let wh = select(1.0 - th, th, dh == 1);
        for (var k = 0u; k < 2u; k++) {
            let si = select(s0, s1, k == 1u);
            let ws = select(1.0 - ts, ts, k == 1u);
            for (var m = 0u; m < 2u; m++) {
                let vi = select(v0, v1, m == 1u);
                let wv = select(1.0 - tv, tv, m == 1u);
                delta += table3(base + i32((hi * 6u + si) * 6u + vi) * 3) * (wh * ws * wv);
            }
        }
    }
    let h2 = rem_euclid(h + delta.x, 1.0) * 6.0;
    let s2 = clamp(s * exp2(delta.y), 0.0, 1.0);
    let v = max_v * exp2(delta.z);
    let c = v * s2;
    return PRO_TO_RGB * (hsv_to_rgb(h2, v, s2) + (max_v * exp2(delta.z) - c));
}
// point_color::PointColors, in HSV of linear ProPhoto RGB with hue in radians.
fn smoothstep01(t: f32) -> f32 {
    return t * t * (3.0 - 2.0 * t);
}
fn point_ramp(x: f32, at: i32, rise: f32, fall: f32) -> f32 {
    let a = table(at);
    let b = table(at + 1);
    let c = table(at + 2);
    let d = table(at + 3);
    var up = 1.0;
    if x < b {
        up = select(powf(smoothstep01((x - a) / (b - a)), rise), 0.0, x <= a);
    }
    var down = 1.0;
    if x > c {
        down = select(powf(smoothstep01((d - x) / (d - c)), fall), 0.0, x >= d);
    }
    return min(up, down);
}
// Visualize Range's selection of this pixel, or -1 without it.
var<private> point_selection: f32;
// point_color::visualize, on the finished color.
fn visualize(out: vec3<f32>) -> vec3<f32> {
    let y = 0.2126 * srgb_decode(out.x) + 0.7152 * srgb_decode(out.y) + 0.0722 * srgb_decode(out.z);
    let gray = srgb_encode(y);
    return vec3(gray) + (out - vec3(gray)) * point_selection;
}
// One swatch at table offset `w`, on linear ProPhoto RGB.
fn point_color(p0: vec3<f32>, w: i32, base: i32) -> vec3<f32> {
    let q = max(p0, vec3(0.0));
    let max_v = max(max(q.x, q.y), q.z);
    if max_v <= 1e-6 {
        if table(w + 22) != 0.0 {
            point_selection = 0.0;
        }
        return p0;
    }
    let min_v = min(min(q.x, q.y), q.z);
    let d0 = max_v - min_v;
    let h = hue_of(q, max_v, d0) * TAU;
    let s = d0 / max_v;
    let v = max_v;
    let ev = srgb_encode(min(v, 1.0));
    let hue_ramp = table(base);
    let hue = table(w);
    let sat = table(w + 1);
    let lum = table(w + 2);
    let d = rem_euclid(h - hue + 3.14159265358979323846, TAU) - 3.14159265358979323846;
    let weight = point_ramp(d * table(w + 3), w + 6, hue_ramp, hue_ramp)
        * point_ramp(sat + (s - sat) * table(w + 4), w + 10, table(base + 1), table(base + 2))
        * point_ramp(lum + (ev - lum) * table(w + 5), w + 14, table(base + 3), table(base + 4))
        * min(s / table(base + 5), 1.0);
    // Visualize Range: note the selection; the finished color is grayed by the rest.
    if table(w + 22) != 0.0 {
        point_selection = weight;
    }
    if weight <= 0.0 {
        return p0;
    }
    let variance = table(w + 21);
    let turn = weight * (table(w + 18) + variance * d);
    var log_s = weight * table(w + 19);
    var log_v = weight * table(w + 20);
    if variance != 0.0 {
        let s2 = clamp(sat + (s - sat) * exp2(table(base + 6) * variance), 1e-4, 1.0);
        let e2 = clamp(lum + (ev - lum) * exp2(table(base + 7) * variance), 1e-4, 1.0);
        log_s += weight * log2(s2 / max(s, 1e-4));
        log_v += weight * log2(srgb_decode(e2) / max(srgb_decode(ev), 1e-6));
    }
    let h2 = rem_euclid((h + turn) / TAU, 1.0) * 6.0;
    let s2 = clamp(s * exp2(log_s), 0.0, 1.0);
    let v2 = v * exp2(log_v);
    let out = hsv_to_rgb(h2, v2, s2) + (v2 - v2 * s2);
    return min(out, max(q, vec3(1.0))) + (p0 - q);
}
// Swatches apply in turn, each to the result of the ones before, on linear ProPhoto RGB.
fn point_swatches(pro: vec3<f32>, base: i32, count: i32) -> vec3<f32> {
    var q = pro;
    for (var i = 0; i < count; i++) {
        q = point_color(q, base + POINT_CONSTANTS + i * POINT_SWATCH, base);
    }
    return q;
}
fn point_colors(rgb: vec3<f32>) -> vec3<f32> {
    return PRO_TO_RGB * point_swatches(RGB_TO_PRO * rgb, offset(P_POINT), i32(p(P_POINT + 1u)));
}
// MaskWeights::apply_point_colors: each mask's own swatches in turn, blended by its weight.
fn mask_point_colors(rgb: vec3<f32>, i: u32) -> vec3<f32> {
    let n = u32(p(P_MASKS));
    let words = u32(p(P_MASK_WORDS));
    let points = offset(P_MASK_POINTS);
    // Where no mask reaches, the visualized swatch selects nothing.
    if table(points) != 0.0 {
        point_selection = 0.0;
    }
    var pro = vec3(0.0);
    var changed = false;
    for (var g = 0u; g < n; g++) {
        let byte = (weights[i * words + g / 4u] >> (8u * (g % 4u))) & 255u;
        let base = i32(table(points + 1 + i32(g) * 2));
        if byte == 0u || base < 0 {
            continue;
        }
        if !changed {
            pro = RGB_TO_PRO * rgb;
            changed = true;
        }
        let w = f32(byte) / 255.0;
        let before = point_selection;
        point_selection = -1.0;
        let out = point_swatches(pro, base, i32(table(points + 2 + i32(g) * 2)));
        point_selection = select(before, point_selection * w, point_selection >= 0.0);
        pro += (out - pro) * w;
    }
    if !changed {
        return rgb;
    }
    return PRO_TO_RGB * pro;
}
// camera_profiles::rgb_table: a look's RGB table, in its own primaries and encoding.
const REC2020_ALPHA: f32 = 1.0992968;
const REC2020_BETA: f32 = 0.01805397;
fn rec2020_encode(v: f32) -> f32 {
    if v < REC2020_BETA {
        return 4.5 * v;
    }
    return REC2020_ALPHA * powf(v, 0.45) - (REC2020_ALPHA - 1.0);
}
fn rec2020_decode(v: f32) -> f32 {
    if v < 4.5 * REC2020_BETA {
        return v / 4.5;
    }
    return powf((v + REC2020_ALPHA - 1.0) / REC2020_ALPHA, 1.0 / 0.45);
}
fn rgb_encode(v: f32, gamma: u32) -> f32 {
    switch gamma {
        case 1u: { return srgb_encode(v); }
        case 2u: { return powf(v, 1.0 / 1.8); }
        case 3u: { return powf(v, 1.0 / 2.2); }
        case 4u: { return rec2020_encode(v); }
        default: { return v; }
    }
}
fn rgb_decode(v: f32, gamma: u32) -> f32 {
    switch gamma {
        case 1u: { return srgb_decode(v); }
        case 2u: { return powf(v, 1.8); }
        case 3u: { return powf(v, 2.2); }
        case 4u: { return rec2020_decode(v); }
        default: { return v; }
    }
}
/// Tetrahedral interpolation in a 3D table of `n` divisions, as `rgb_table::tetrahedral`.
fn rgb_lookup_3d(base: i32, n: u32, q: vec3<f32>) -> vec3<f32> {
    let scaled = q * f32(n - 1u);
    let cell = min(vec3<u32>(scaled), vec3(n - 2u));
    let f = scaled - vec3<f32>(cell);
    let n_i = i32(n);
    let origin = base + 3 * ((i32(cell.x) * n_i + i32(cell.y)) * n_i + i32(cell.z));
    let dr = 3 * n_i * n_i;
    let dg = 3 * n_i;
    let db = 3;
    let c000 = table3(origin);
    let c111 = table3(origin + dr + dg + db);
    var a: vec3<f32>;
    var b: vec3<f32>;
    var w: vec3<f32>;
    if f.x > f.y {
        if f.y > f.z {
            a = table3(origin + dr);
            b = table3(origin + dr + dg);
            w = vec3(f.x, f.y, f.z);
        } else if f.x > f.z {
            a = table3(origin + dr);
            b = table3(origin + dr + db);
            w = vec3(f.x, f.z, f.y);
        } else {
            a = table3(origin + db);
            b = table3(origin + dr + db);
            w = vec3(f.z, f.x, f.y);
        }
    } else if f.z > f.y {
        a = table3(origin + db);
        b = table3(origin + dg + db);
        w = vec3(f.z, f.y, f.x);
    } else if f.z > f.x {
        a = table3(origin + dg);
        b = table3(origin + dg + db);
        w = vec3(f.y, f.z, f.x);
    } else {
        a = table3(origin + dg);
        b = table3(origin + dr + dg);
        w = vec3(f.y, f.x, f.z);
    }
    return c000 + w.x * (a - c000) + w.y * (b - a) + w.z * (c111 - b);
}
fn rgb_lookup_1d(base: i32, n: u32, q: vec3<f32>) -> vec3<f32> {
    var out: vec3<f32>;
    for (var k = 0; k < 3; k++) {
        let scaled = q[k] * f32(n - 1u);
        let i = min(u32(scaled), n - 2u);
        let lo = table(base + 3 * i32(i) + k);
        let hi = table(base + 3 * i32(i + 1u) + k);
        out[k] = lo + (hi - lo) * (scaled - f32(i));
    }
    return out;
}
fn rgb_table(rgb: vec3<f32>) -> vec3<f32> {
    return matrix(P_RGB_BACK) * rgb_table_in_space(matrix(P_RGB_INTO) * rgb);
}
// RgbTable::apply_hdr: each channel overrange-encoded for the table, what encodes
// above 1 added back to its output in that encoding.
fn rgb_table_hdr(rgb: vec3<f32>) -> vec3<f32> {
    let linear = matrix(P_RGB_INTO) * rgb;
    var e: vec3<f32>;
    for (var k = 0; k < 3; k++) {
        e[k] = sign(linear[k]) * overrange_encode(abs(linear[k]));
    }
    let over = max(e - vec3(1.0), vec3(0.0));
    let out = rgb_table_in_space(e - over) + over;
    var back: vec3<f32>;
    for (var k = 0; k < 3; k++) {
        back[k] = sign(out[k]) * overrange_decode(abs(out[k]));
    }
    return matrix(P_RGB_BACK) * back;
}
// The table on linear values in its own primaries (`RgbTable::apply_in_space`).
fn rgb_table_in_space(linear: vec3<f32>) -> vec3<f32> {
    let base = offset(P_RGB);
    let n = u32(p(P_RGB + 2u));
    let gamma = u32(p(P_RGB + 3u));
    let amount = p(P_RGB + 5u);
    var full: vec3<f32>;
    for (var k = 0; k < 3; k++) {
        full[k] = sign(linear[k]) * rgb_encode(abs(linear[k]), gamma);
    }
    let q = clamp(full, vec3(0.0), vec3(1.0));
    var looked: vec3<f32>;
    if p(P_RGB + 1u) == 1.0 {
        looked = rgb_lookup_1d(base, n, q);
    } else {
        looked = rgb_lookup_3d(base, n, q);
    }
    var out = q + amount * (looked - q);
    if p(P_RGB + 4u) != 0.0 {
        out += full - q;
    } else {
        out = clamp(out, vec3(0.0), vec3(1.0));
    }
    for (var k = 0; k < 3; k++) {
        out[k] = sign(out[k]) * rgb_decode(abs(out[k]), gamma);
    }
    return out;
}
// color_grade_curves::ChannelCurves::channel: channel `c` of linear ProPhoto RGB
// through the gain curve stored at `base` (`GRADE_SAMPLES` RGB triples).
fn grade_channel_at(base: i32, c: i32, v: f32) -> f32 {
    let f = powf(clamp(v, 0.0, 1.0), 1.0 / 2.2) * f32(GRADE_SAMPLES - 1u);
    let i = min(u32(f), GRADE_SAMPLES - 2u);
    let t = f - f32(i);
    let g = table(base + i32(i) * 3 + c) * (1.0 - t) + table(base + i32(i + 1u) * 3 + c) * t;
    return v * g;
}
fn grade_channel(c: i32, v: f32) -> f32 {
    return grade_channel_at(offset(P_GRADE), c, v);
}
// ChannelCurves::apply_hdr: each channel graded in `to_hdr_domain`, whose 1 is
// HDR_GRADE_TOP; above it the gain at it. Linear ProPhoto, not negative, in and out.
const HDR_GRADE_TOP: f32 = 16.0;
const HDR_GRADE_BOOST: f32 = 0.1;
fn grade_hdr_channel(c: i32, v: f32) -> f32 {
    let k = (HDR_GRADE_TOP - 1.0) / HDR_GRADE_TOP;
    let x = min(v, HDR_GRADE_TOP);
    let u = clamp(grade_channel(c, x / (1.0 + x * k)), 0.0, 1.0);
    var graded = u / (1.0 - u * k);
    // color_grade_curves::hdr_boost: above white the change's log grows by up to
    // HDR_GRADE_BOOST, by stops above white up to three.
    if x > 1.0 && graded > 0.0 {
        let w = 1.0 + HDR_GRADE_BOOST * min(log2(x) / 3.0, 1.0);
        graded = x * pow(graded / x, w);
    }
    if v <= HDR_GRADE_TOP {
        return graded;
    }
    return v * graded / HDR_GRADE_TOP;
}
fn grade_hdr(pro: vec3<f32>) -> vec3<f32> {
    let q = max(pro, vec3(0.0));
    return vec3(grade_hdr_channel(0, q.x), grade_hdr_channel(1, q.y), grade_hdr_channel(2, q.z));
}
// color_grade_curves::ChannelCurves: a gain curve per channel of linear ProPhoto RGB.
fn grade(rgb: vec3<f32>) -> vec3<f32> {
    let base = offset(P_GRADE);
    let q = RGB_TO_PRO * rgb;
    let out = vec3(
        grade_channel_at(base, 0, q.x),
        grade_channel_at(base, 1, q.y),
        grade_channel_at(base, 2, q.z),
    );
    return PRO_TO_RGB * out;
}
// MaskWeights::apply_curves_and_grades: sequential per-mask Point Curves then
// Color Grading in linear ProPhoto RGB, blended once per mask by spatial weight.
fn local_curves_and_grades(rgb: vec3<f32>, i: u32) -> vec3<f32> {
    let n = u32(p(P_MASKS));
    let words = u32(p(P_MASK_WORDS));
    let curves_hdr = select(-1, offset(P_MASK_CURVES), V_LOCAL_CURVES);
    let grades_hdr = offset(P_MASK_GRADES);
    var pro = vec3(0.0);
    var changed = false;
    for (var g = 0u; g < n; g++) {
        let byte = (weights[i * words + g / 4u] >> (8u * (g % 4u))) & 255u;
        if byte == 0u {
            continue;
        }
        var m_off = -1;
        var r_off = -1;
        var g_off = -1;
        var b_off = -1;
        var refine = 1.0;
        var has_c = false;
        if V_LOCAL_CURVES && curves_hdr >= 0 {
            let entry = curves_hdr + i32(g * 5u);
            m_off = i32(table(entry));
            r_off = i32(table(entry + 1));
            g_off = i32(table(entry + 2));
            b_off = i32(table(entry + 3));
            refine = table(entry + 4);
            has_c = m_off >= 0 || r_off >= 0 || g_off >= 0 || b_off >= 0;
        }
        var grade_base = -1;
        if grades_hdr >= 0 {
            grade_base = i32(table(grades_hdr + i32(g)));
        }
        if !has_c && grade_base < 0 {
            continue;
        }
        if !changed {
            pro = RGB_TO_PRO * rgb;
            changed = true;
        }
        var out = pro;
        if V_LOCAL_CURVES && has_c {
            let q = vec3(
                srgb_encode(clamp(out.x, 0.0, 1.0)),
                srgb_encode(clamp(out.y, 0.0, 1.0)),
                srgb_encode(clamp(out.z, 0.0, 1.0)),
            );
            var m = q;
            if m_off >= 0 {
                m = smooth_curve_sdr(q, m_off, 4096u);
                if refine < 1.0 {
                    let per = vec3(
                        clamp(lut(m_off, 4096u, q.x), 0.0, 1.0),
                        clamp(lut(m_off, 4096u, q.y), 0.0, 1.0),
                        clamp(lut(m_off, 4096u, q.z), 0.0, 1.0),
                    );
                    m = refine_saturation(q, m, per, refine);
                }
            }
            var c0 = m.x;
            if r_off >= 0 {
                c0 = lut(r_off, 4096u, m.x);
            }
            var c1 = m.y;
            if g_off >= 0 {
                c1 = lut(g_off, 4096u, m.y);
            }
            var c2 = m.z;
            if b_off >= 0 {
                c2 = lut(b_off, 4096u, m.z);
            }
            out = vec3(srgb_decode(c0), srgb_decode(c1), srgb_decode(c2));
        }
        if grade_base >= 0 {
            out = vec3(
                grade_channel_at(grade_base, 0, out.x),
                grade_channel_at(grade_base, 1, out.y),
                grade_channel_at(grade_base, 2, out.z),
            );
        }
        let w = f32(byte) / 255.0;
        pro = pro + (out - pro) * w;
    }
    if !changed {
        return rgb;
    }
    return PRO_TO_RGB * pro;
}
fn srgb_to_lab(q: vec3<f32>) -> vec3<f32> {
    let a = vec3(
        0.41222146 * q.x + 0.53633255 * q.y + 0.051445995 * q.z,
        0.2119035 * q.x + 0.6806995 * q.y + 0.10739696 * q.z,
        0.08830246 * q.x + 0.28171885 * q.y + 0.6299787 * q.z,
    );
    let b = vec3(cbrt(a.x), cbrt(a.y), cbrt(a.z));
    return vec3(
        0.21045426 * b.x + 0.7936178 * b.y - 0.004072047 * b.z,
        1.9779985 * b.x - 2.4285922 * b.y + 0.4505937 * b.z,
        0.025904037 * b.x + 0.78277177 * b.y - 0.80867577 * b.z,
    );
}
fn lab_to_srgb(q: vec3<f32>) -> vec3<f32> {
    let a = vec3(
        q.x + 0.39633778 * q.y + 0.21580376 * q.z,
        q.x - 0.105561346 * q.y - 0.06385417 * q.z,
        q.x - 0.08948418 * q.y - 1.2914855 * q.z,
    );
    let b = a * a * a;
    return vec3(
        4.0767417 * b.x - 3.3077116 * b.y + 0.23096994 * b.z,
        -1.268438 * b.x + 2.6097574 * b.y - 0.3413194 * b.z,
        -0.0041960863 * b.x - 0.7034186 * b.y + 1.7076147 * b.z,
    );
}
// effects::Effects::defringe_color
fn defringe_step(x: f32) -> f32 {
    let t = clamp((x + 0.025) / 0.05, 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
fn defringe(lab_in: vec3<f32>, h: f32) -> vec3<f32> {
    var lab = lab_in;
    var centers = array<f32, 2>(0.875, 0.46);
    for (var i = 0u; i < 2u; i++) {
        let amount = p(P_DEFRINGE + i);
        if amount == 0.0 { continue; }
        let lo = (p(P_DEFRINGE_RANGES + i * 2u) - 0.5) * 0.5;
        let hi = (p(P_DEFRINGE_RANGES + i * 2u + 1u) - 0.5) * 0.5;
        let d = rem_euclid(h - centers[i] + 0.5, 1.0) - 0.5;
        let w = defringe_step(d - lo) * defringe_step(hi - d);
        let chroma = length(lab.yz);
        let strength = (1.0 - 0.45 * exp(-chroma / 0.09)) * (1.0 - exp(-amount * 20.0 / 2.5));
        let k = 1.0 - w * strength;
        lab.y *= k;
        lab.z *= k;
    }
    return lab;
}
/// Oklab color controls after the measured mixer: hue angle round trip, Defringe and
/// Monochrome.
fn adjust(lab_in: vec3<f32>) -> vec3<f32> {
    var lab = lab_in;
    let chroma = length(lab.yz);
    let hue = rem_euclid(atan2(lab.z, lab.y), TAU) / TAU;
    let angle = hue * TAU;
    lab.x = clamp(lab.x, 0.0, 1.0);
    lab.y = cos(angle) * chroma;
    lab.z = sin(angle) * chroma;
    lab = defringe(lab, hue);
    // Black & white renders have the mix's grid.
    if offset(P_GRAY_GRID) >= 0 {
        // `black_white::gray`: the chart tables scale the color to its gray.
        let scaled = mixer(max(lab_to_srgb(lab), vec3(0.0)), offset(P_GRAY_GRID));
        let y = max(dot(scaled, vec3(0.2126, 0.7152, 0.0722)), 0.0);
        lab.x = clamp(pow(y, 1.0 / 3.0), 0.0, 1.0);
        lab.y = 0.0;
        lab.z = 0.0;
    }
    return lab;
}
// rendered::rendered_from_scene: a rendered file's linear values from its pseudo-scene
// `s`, Camera Raw's default rendering of it: the white curve (DNG RGBTone), then the
// ACR3 tone curve (PV2012's operator), both from `rendered::gpu_tables` at `base`.
fn rendered_from_scene(sample: vec3<f32>, base: i32) -> vec3<f32> {
    // Not a number, infinite or negative: 0, as on the CPU.
    let s = select(vec3(0.0), sample, (sample > vec3(0.0)) & (sample < vec3(3.0e38)));
    let lo = min(min(s.x, s.y), s.z);
    let hi = max(max(s.x, s.y), s.z);
    var u = vec3(log_curve(base, RENDERED_WHITE, lo));
    if hi - lo > 1e-12 {
        u = u + (log_curve(base, RENDERED_WHITE, hi) - u) * (s - lo) / (hi - lo);
    }
    return pv2012_tone(clamp(u, vec3(0.0), vec3(1.0)), base + i32(RENDERED_WHITE.z));
}
// negative::Inversion::apply: a scanned negative's positive, 0 at the black point.
fn negative(sample: vec3<f32>) -> vec3<f32> {
    let log_base = vec3(p(P_NEGATIVE + 2u), p(P_NEGATIVE + 3u), p(P_NEGATIVE + 4u));
    let black = vec3(p(P_NEGATIVE + 5u), p(P_NEGATIVE + 6u), p(P_NEGATIVE + 7u));
    let stretch = vec3(p(P_NEGATIVE + 8u), p(P_NEGATIVE + 9u), p(P_NEGATIVE + 10u));
    let white = vec3(p(P_NEGATIVE + 11u), p(P_NEGATIVE + 12u), p(P_NEGATIVE + 13u));
    let scale = vec3(p(P_NEGATIVE + 14u), p(P_NEGATIVE + 15u), p(P_NEGATIVE + 16u));
    // Not `max`, which may keep a NaN: one is the densest film, as on the CPU.
    let v = select(vec3(1e-6), sample, sample > vec3(1e-6));
    var d = log_base - log2(v);
    if p(P_NEGATIVE + 1u) != 0.0 {
        d = vec3((d.x + d.y + d.z) / 3.0);
    }
    // Relative to the white, so the bound applies to the output as rendered.
    let x = clamp((d - black) * stretch, vec3(-30.0), white + vec3(16.0));
    return max(exp2(x - white) - exp2(-white), vec3(0.0)) * scale;
}
// Projects linear ProPhoto RGB colors with a negative channel back along the ray
// toward achromatic (`max(R, G, B)`) until the smallest channel reaches 0, matching
// `camera_profiles::clamp_gamut_hue_preserving`.
fn clamp_gamut_hue_preserving(rgb: vec3<f32>) -> vec3<f32> {
    let ach = max(rgb.x, max(rgb.y, rgb.z));
    let mn = min(rgb.x, min(rgb.y, rgb.z));
    if mn < 0.0 && ach > 0.0 {
        let denom = ach - mn;
        if denom > 0.0 {
            let scale = ach / denom;
            return max(vec3(ach) - (vec3(ach) - rgb) * scale, vec3(0.0));
        }
    }
    return rgb;
}
// S1: scene_color.
fn scene_color(sample_in: vec3<f32>, apply_local: bool) -> vec3<f32> {
    var sample = sample_in;
    if p(P_NEGATIVE) != 0.0 {
        if p(P_NEGATIVE + 17u) != 0.0 {
            sample = rendered_from_scene(sample, offset(P_NEGATIVE + 18u));
        }
        sample = negative(sample);
    }
    var wb = vec3(1.0);
    if (V_MASKS && masked && apply_local) {
        let temp = vec3(p(P_LOCAL_WB), p(P_LOCAL_WB + 1u), p(P_LOCAL_WB + 2u));
        let tint = vec3(p(P_LOCAL_WB + 3u), p(P_LOCAL_WB + 4u), p(P_LOCAL_WB + 5u));
        wb = exp2(delta[L_TEMPERATURE] * temp + delta[L_TINT] * tint);
    }
    // Each channel held at the camera stage's clip; not `min`, which a NaN sample
    // would take to it.
    let clip = vec3(p(P_CAMERA_CLIP), p(P_CAMERA_CLIP + 1u), p(P_CAMERA_CLIP + 2u));
    let held = select(sample, clip, sample > clip);
    let c = held * vec3(p(P_WB), p(P_WB + 1u), p(P_WB + 2u)) * wb;
    var pro = matrix(P_CAMERA) * c;
    var hue_weight = p(P_HUE_WEIGHT);
    if V_MASKS && masked && apply_local && light_coverage > 0.0 {
        // The photo's white balance over what the masks' lights leave of the pixel.
        let lit = held * wb;
        let rest = 1.0 - light_coverage;
        pro = rest * pro + vec3(dot(light_camera[0], lit), dot(light_camera[1], lit), dot(light_camera[2], lit));
        hue_weight = rest * hue_weight + light_hue;
    }
    if p(P_OPEN_GAMUT_CLAMP) != 0.0 {
        pro = clamp_gamut_hue_preserving(pro);
    }
    let hue = offset(P_HUE);
    if hue >= 0 {
        // An HDR profile's tables look up overrange-encoded values (`camera_color`).
        if p(P_HDR_PROFILE) != 0.0 {
            pro = table_apply_overrange(table_at(P_HUE), pro, offset(P_HUE2), hue_weight);
        } else {
            pro = table_apply(table_at(P_HUE), pro, offset(P_HUE2), hue_weight);
        }
    }
    return calibrate(PRO_TO_RGB * pro * p(P_PROFILE_SCALE));
}
// S2: exposure_stage, returning linear ProPhoto.
fn exposure_stage(color: vec3<f32>, apply_local: bool) -> vec3<f32> {
    var wide = TO_2020 * color;
    if (V_MASKS && masked && apply_local) {
        let exposure = exp2(delta[L_EXPOSURE]);
        let tint = exp2(vec3(delta[L_COLOR], delta[L_COLOR + 1u], delta[L_COLOR + 2u]));
        wide = wide * p(P_EXPOSURE) * exposure * tint;
    } else {
        wide = wide * p(P_EXPOSURE);
    }
    return RGB_TO_PRO * (FROM_2020 * wide);
}
// Post-GlobalTone negative Clarity (`clarity::eval_neg_ev` / `eval_neg_ev_sdr`).
// Evaluates unconditionally on `scene_global_inner(vec3(clarity_l255), false).x`
// (matching `LocalToneMap::prepare_neg_clarity` and `post_neg_clarity_gain`).
fn post_neg_clarity(
    toned: vec3<f32>,
    pos: vec2<f32>,
    clarity_l255: f32,
) -> vec3<f32> {
    if !V_CLARITY || !V_LOCAL || p(P_LOCAL) == 0.0 {
        return toned;
    }
    let c = offset(P_LOCAL_A + 2u);
    if c < 0 {
        return toned;
    }
    let s = clamp(-p(P_CLARITY_SLIDER), 0.0, 1.0);
    if s <= 0.0 || clarity_l255 <= 1e-9 {
        return toned;
    }
    let l255 = max(scene_global_inner(vec3(clarity_l255), false).x, 0.0);
    if l255 <= 1e-9 {
        return toned;
    }
    let w = u32(p(P_LOCAL_SIZE));
    let h = u32(p(P_LOCAL_SIZE + 1u));
    let fx = clamp((pos.x + 0.5) * p(P_LOCAL_SCALE) - 0.5, 0.0, f32(w - 1u));
    let fy = clamp((pos.y + 0.5) * p(P_LOCAL_SCALE + 1u) - 0.5, 0.0, f32(h - 1u));
    let ix = u32(fx);
    let iy = u32(fy);
    let jx = min(ix + 1u, w - 1u);
    let jy = min(iy + 1u, h - 1u);
    let tx = fx - f32(ix);
    let ty = fy - f32(iy);
    let top = table(c + i32(iy * w + ix)) * (1.0 - tx) + table(c + i32(iy * w + jx)) * tx;
    let bot = table(c + i32(jy * w + ix)) * (1.0 - tx) + table(c + i32(jy * w + jx)) * tx;
    let sq_b = top * (1.0 - ty) + bot * ty;
    let alpha = s * (1.0003388 + s * (-0.3132731 + s * 0.0315573));
    let sq_l = sqrt(l255);
    let q = sqrt(sq_l);
    let u = clamp((q - 0.26730) / (0.68648 - 0.26730), 0.0, 1.0);
    var a_eff = alpha * (u * u * u * (u * (6.0 * u - 15.0) + 10.0));
    if !V_HDR {
        let uh = clamp((0.953 - l255) / (0.953 - 0.400), 0.0, 1.0);
        a_eff *= uh * uh * (3.0 - 2.0 * uh);
    }
    let sq_out = sq_l + a_eff * (sq_b - sq_l);
    if sq_out <= 1e-9 {
        return toned;
    }
    var ev = 2.0 * log2(sq_out / sq_l);
    if !V_HDR {
        ev = min(ev, 1.0);
    }
    return toned * exp2(ev);
}
// S3: scene_stage.
fn scene_stage(pro_in: vec3<f32>, pos: vec2<f32>, clarity_lum: f32, clarity_l255: f32, i: u32) -> vec3<f32> {
    var dehaze = p(P_DEHAZE);
    if (V_MASKS && masked) {
        let md = delta[L_DEHAZE];
        if md < 0.0 && p(P_HAZE_RENDERED) == 0.0 {
            dehaze = max(dehaze + 1.25 * md, -1.0);
        } else if md > 0.0 && V_HDR {
            let t = clamp((md - 0.6) / (1.0 - 0.6), 0.0, 1.0);
            dehaze += md * (1.0 + 0.1 * t);
        } else {
            dehaze = max(dehaze + md, -1.0);
        }
    }
    if !V_DEHAZE {
        dehaze = 0.0;
    }
    if V_VIGNETTE && p(P_VIGNETTE + 1u) == 1.0 {
        let rv = vignette_radial_at(i);
        let amount = p(P_VIGNETTE);
        let white = p(P_VIGNETTE + 10u);
        if amount < 0.0 {
            var g_hp: f32;
            if p(P_VIGNETTE + 2u) > 0.0 {
                var dehazed = pro_in;
                if dehaze > 0.0 {
                    dehazed = dehaze_positive(dehazed, dehaze, pos, 1.0);
                } else if dehaze < 0.0 {
                    dehazed = dehaze_negative(dehazed, dehaze, pos, 1.0);
                }
                g_hp = vignette_darkening_gain_for(dehazed, rv.x, rv.y, white);
            } else {
                g_hp = vignette_darkening_gain(rv.x, rv.y);
            }
            var tone_gain = 1.0;
            if V_LOCAL && p(P_LOCAL) != 0.0 {
                tone_gain = local_gain(pos, clarity_lum, clarity_lum * g_hp);
            }
            var pro = pro_in * tone_gain;
            if dehaze > 0.0 {
                pro = dehaze_positive(pro, dehaze, pos, tone_gain);
            } else if dehaze < 0.0 {
                pro = dehaze_negative(pro, dehaze, pos, tone_gain);
            }
            pro *= g_hp;
            let toned = scene_global(pro);
            if (V_MASKS && masked) && delta[L_WHITES] != 0.0 {
                return post_neg_clarity(scene_mask(toned, delta[L_WHITES]), pos, clarity_l255);
            }
            return post_neg_clarity(toned, pos, clarity_l255);
        }
        let opacity = srgb_decode(amount) * srgb_decode(rv.y);
        var tone_gain = 1.0;
        if V_LOCAL && p(P_LOCAL) != 0.0 {
            let lum_hp = clarity_lum + (white - clarity_lum) * opacity;
            tone_gain = local_gain(pos, clarity_lum, lum_hp);
        }
        var dehazed = pro_in * tone_gain;
        if dehaze > 0.0 {
            dehazed = dehaze_positive(dehazed, dehaze, pos, tone_gain);
        } else if dehaze < 0.0 {
            dehazed = dehaze_negative(dehazed, dehaze, pos, tone_gain);
        }
        let hp = dehazed + (vec3(white * tone_gain) - dehazed) * opacity;
        let toned = scene_global(hp);
        if (V_MASKS && masked) && delta[L_WHITES] != 0.0 {
            return post_neg_clarity(scene_mask(toned, delta[L_WHITES]), pos, clarity_l255);
        }
        return post_neg_clarity(toned, pos, clarity_l255);
    }
    var pro = pro_in;
    var tone_gain = 1.0;
    if V_LOCAL && p(P_LOCAL) != 0.0 {
        tone_gain = local_gain(pos, clarity_lum, clarity_lum);
        pro *= tone_gain;
    }
    if dehaze > 0.0 {
        pro = dehaze_positive(pro, dehaze, pos, tone_gain);
    } else if dehaze < 0.0 {
        pro = dehaze_negative(pro, dehaze, pos, tone_gain);
    }
    let toned = scene_global(pro);
    if (V_MASKS && masked) && delta[L_WHITES] != 0.0 {
        return post_neg_clarity(scene_mask(toned, delta[L_WHITES]), pos, clarity_l255);
    }
    return post_neg_clarity(toned, pos, clarity_l255);
}
fn process_pixel(i: u32, pos: vec2<f32>) -> vec3<f32> {
    point_selection = -1.0;
    var color: vec3<f32>;
    if V_KEPT_READ || size.z == 1u {
        color = vec3(kept[i * 3u], kept[i * 3u + 1u], kept[i * 3u + 2u]);
    } else {
        color = scene_color(vec3(samples[i * 3u], samples[i * 3u + 1u], samples[i * 3u + 2u]), true);
        if size.z == 2u {
            kept[i * 3u] = color.x;
            kept[i * 3u + 1u] = color.y;
            kept[i * 3u + 2u] = color.z;
        }
    }
    let scene_in = exposure_stage(color, true);
    var clarity_scene = scene_in;
    // Local tone (Shadows/Highlights base and Clarity) reads fine detail on the same
    // pre-mask basis as its measured map.
    if V_LOCAL && V_MASKS && masked {
        if light_coverage > 0.0
            || delta[L_TEMPERATURE] != 0.0 || delta[L_TINT] != 0.0 || delta[L_EXPOSURE] != 0.0
            || delta[L_COLOR] != 0.0 || delta[L_COLOR + 1u] != 0.0 || delta[L_COLOR + 2u] != 0.0 {
            var original = color;
            if light_coverage > 0.0 || delta[L_TEMPERATURE] != 0.0 || delta[L_TINT] != 0.0 {
                original = scene_color(vec3(samples[i * 3u], samples[i * 3u + 1u], samples[i * 3u + 2u]), false);
            }
            clarity_scene = exposure_stage(original, false);
        }
    }
    let clarity_lum = dot(clarity_scene, vec3(0.2880402, 0.7118741, 0.0000857));
    let clarity_l255 = max(dot(clarity_scene, vec3(0.25, 0.50, 0.25)), 0.0);
    let scene = scene_stage(scene_in, pos, clarity_lum, clarity_l255, i);
    // An HDR master is written as it is after the profile, unclipped.
    if V_HDR {
        return hdr_finish(scene);
    }
    // S4: profile_stage.
    var rgb = profile_finish(scene, i);
    // color_stage
    rgb = reference_curves(rgb);
    if V_COLOR && offset(P_MIXER) >= 0 {
        // Saturation below −50: a fade to the luminance the color has
        // through the other sliders.
        var source = rgb;
        if offset(P_GRAY_SOURCE) >= 0 {
            source = mixer(rgb, offset(P_GRAY_SOURCE));
        }
        let y = dot(source, vec3(0.2126, 0.7152, 0.0722));
        rgb = mixer(rgb, offset(P_MIXER));
        rgb = mix(rgb, vec3(y), p(P_SATURATION_GRAY));
    }
    if V_COLOR && offset(P_POINT) >= 0 {
        rgb = point_colors(rgb);
    }
    if V_MASKS && V_LOCAL_POINTS && offset(P_MASK_POINTS) >= 0 {
        rgb = mask_point_colors(rgb, i);
    }
    // Black & white: the gray first, then a look's table, global grading and
    // mask Color Grading tone it, as `black_white_stage` (#1187).
    let black_white = V_COLOR && offset(P_GRAY_GRID) >= 0;
    if !black_white {
        if V_COLOR && offset(P_RGB) >= 0 && p(P_RGB + 5u) != 0.0 {
            rgb = rgb_table(rgb);
        }
        if (V_MASKS && masked) && (delta[L_HUE] != 0.0 || delta[L_SATURATION] != 0.0) {
            var lab = srgb_to_lab(rgb);
            let angle = radians(delta[L_HUE]);
            let k = max(1.0 + delta[L_SATURATION], 0.0);
            let a = lab.y;
            let b = lab.z;
            lab.y = (a * cos(angle) - b * sin(angle)) * k;
            lab.z = (a * sin(angle) + b * cos(angle)) * k;
            rgb = lab_to_srgb(lab);
        }
        if (V_MASKS && masked) && delta[L_BLACKS] != 0.0 {
            rgb = local_blacks_sdr(delta[L_BLACKS], rgb);
        }
        if V_COLOR && offset(P_GRADE) >= 0 {
            rgb = grade(rgb);
        }
        if V_MASKS && masked && (V_LOCAL_CURVES || offset(P_MASK_GRADES) >= 0) {
            rgb = local_curves_and_grades(rgb, i);
        }
    }
    let needs_lab = (V_COLOR && p(P_ADJUST) != 0.0) || black_white;
    // When no Oklab adjustment runs and `rgb` lies strictly inside `[0.0001, 0.985]^3`,
    // Oklab `L` is mathematically guaranteed inside `(0.04, 0.999) ⊂ [0, 1]`, so
    // `lab_to_srgb(clamp_L(srgb_to_lab(rgb))) == rgb`.
    if needs_lab || any(rgb < vec3(0.0001)) || any(rgb > vec3(0.985)) {
        var lab = srgb_to_lab(rgb);
        if black_white && (V_MASKS && masked) && (delta[L_HUE] != 0.0 || delta[L_SATURATION] != 0.0) {
            let angle = radians(delta[L_HUE]);
            let k = max(1.0 + delta[L_SATURATION], 0.0);
            let a = lab.y;
            let b = lab.z;
            lab.y = (a * cos(angle) - b * sin(angle)) * k;
            lab.z = (a * sin(angle) + b * cos(angle)) * k;
        }
        if V_COLOR && p(P_ADJUST) != 0.0 {
            lab = adjust(lab);
        } else {
            lab.x = clamp(lab.x, 0.0, 1.0);
        }
        rgb = lab_to_srgb(lab);
        if black_white
            && (offset(P_GRADE) >= 0
                || (offset(P_RGB) >= 0 && p(P_RGB + 5u) != 0.0)
                || (V_MASKS && masked && (delta[L_BLACKS] != 0.0 || V_LOCAL_CURVES || offset(P_MASK_GRADES) >= 0)))
        {
            if V_COLOR && offset(P_RGB) >= 0 && p(P_RGB + 5u) != 0.0 {
                rgb = rgb_table(rgb);
            }
            if (V_MASKS && masked) && delta[L_BLACKS] != 0.0 {
                rgb = local_blacks_sdr(delta[L_BLACKS], rgb);
            }
            if V_COLOR && offset(P_GRADE) >= 0 {
                rgb = grade(rgb);
            }
            if V_MASKS && masked && (V_LOCAL_CURVES || offset(P_MASK_GRADES) >= 0) {
                rgb = local_curves_and_grades(rgb, i);
            }
            lab = srgb_to_lab(rgb);
            lab.x = clamp(lab.x, 0.0, 1.0);
            rgb = lab_to_srgb(lab);
        }
    }
    if V_LINEAR_REC2020 {
        return vec3<f32>(
            0.627403896 * rgb.x + 0.329283038 * rgb.y + 0.043313066 * rgb.z,
            0.069097289 * rgb.x + 0.919540395 * rgb.y + 0.011362316 * rgb.z,
            0.016391439 * rgb.x + 0.088013308 * rgb.y + 0.895595253 * rgb.z,
        );
    }
    // Single-pass dual output: write ProPhoto judged values into the second half of `output`
    // before Visualize Range (which only grays the shown sRGB frame).
    if V_JUDGED {
        let linear = SRGB_TO_PROPHOTO * rgb;
        var pro_out: vec3<f32>;
        for (var k = 0; k < 3; k++) {
            let v = clamp(linear[k], 0.0, 1.0);
            let encoded = select(powf(v, 1.0 / 1.8), 16.0 * v, v < ROMM_LINEAR);
            pro_out[k] = clamp(encoded, 0.0, 1.0);
        }
        let j = (size.x + i) * 3u;
        output[j] = pro_out.x;
        output[j + 1u] = pro_out.y;
        output[j + 2u] = pro_out.z;
    }
    // Each channel clipped on its own, as Camera Raw does (`OutputSpace::from_srgb_linear`).
    var out: vec3<f32>;
    if V_OUTPUT_SPACE == 0u {
        for (var k = 0; k < 3; k++) {
            out[k] = clamp(srgb_encode(clamp(rgb[k], 0.0, 1.0)), 0.0, 1.0);
        }
    } else if V_OUTPUT_SPACE == 1u {
        let linear = SRGB_TO_ADOBE * rgb;
        for (var k = 0; k < 3; k++) {
            out[k] = clamp(powf(clamp(linear[k], 0.0, 1.0), 1.0 / ADOBE_GAMMA), 0.0, 1.0);
        }
    } else {
        let linear = SRGB_TO_PROPHOTO * rgb;
        for (var k = 0; k < 3; k++) {
            let v = clamp(linear[k], 0.0, 1.0);
            let encoded = select(powf(v, 1.0 / 1.8), 16.0 * v, v < ROMM_LINEAR);
            out[k] = clamp(encoded, 0.0, 1.0);
        }
    }
    // Visualize Range grays the sRGB photo shown; a render in another space (an
    // export, or the ProPhoto render the histogram and warnings judge) never shows it.
    if (V_COLOR || V_LOCAL_POINTS) && V_OUTPUT_SPACE == 0u && point_selection >= 0.0 {
        out = visualize(out);
    }
    return out;
}

@compute @workgroup_size(256)
fn develop(@builtin(workgroup_id) group: vec3<u32>, @builtin(local_invocation_index) local: u32) {
    let i = (group.y * size.y + group.x) * 256u + local;
    if i >= size.x {
        return;
    }
    let pos = vec2(positions[i * 2u], positions[i * 2u + 1u]);
    var out = vec3(1.0);
    // Positions outside the photo are uploaded as OUTSIDE; Lightroom shows white there.
    if pos.x > OUTSIDE {
        load_delta(i);
        out = process_pixel(i, pos);
    } else if V_JUDGED {
        let j = (size.x + i) * 3u;
        output[j] = 1.0;
        output[j + 1u] = 1.0;
        output[j + 2u] = 1.0;
    }
    output[i * 3u] = out.x;
    output[i * 3u + 1u] = out.y;
    output[i * 3u + 2u] = out.z;
}
