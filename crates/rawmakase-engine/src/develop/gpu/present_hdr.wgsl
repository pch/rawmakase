// An HDR master's preview finishing after the develop stage's HDR variant, on its
// pixels still on the device (linear ProPhoto, 1 = graphics white): sharpening on
// their sRGB-curve-encoded values, unclipped, with ProPhoto luminance; the HDR limit;
// then extended sRGB for the window, each channel held to the display's headroom,
// into a half-float texture, with the clipping warning and Visualize HDR drawn into
// it where asked; or a threshold view of the master after the limit, into
// the 8-bit texture the viewport draws in place of the photo. Ports of
// `quality::hdr::master` after `render_base`, of `color::hdr_output::extended_srgb` and
// of `threshold::view_hdr`; the CPU versions are the reference.
struct Params {
    // Developed buffer size, and the rectangle of it that is shown.
    width: u32, height: u32, crop_x: u32, crop_y: u32,
    crop_w: u32, crop_h: u32, radius: u32, sharpen: u32,
    amount: f32, threshold: f32, halo: f32, dark: f32,
    // The HDR limit's peak and the display's headroom, both over graphics white;
    // `master` writes the limited master back into `pixels` instead of the window's;
    // `view` 1 or 2 writes the highlights' or the shadows' threshold view into
    // `view_out` instead, judged against `judge`.
    peak: f32, headroom: f32, master: u32, view: u32,
    // Linear ProPhoto to linear sRGB primaries, row by row, then the view and marks'
    // thresholds and headroom: light at `beyond_at` (`HIGHLIGHT_CLIP` × peak) or above
    // shows as beyond the headroom, a channel at or below `crushed_at` as crushed in
    // Melissa RGB, and `judge` is the headroom light is judged by.
    m00: f32, m01: f32, m02: f32, m10: f32,
    m11: f32, m12: f32, m20: f32, m21: f32,
    m22: f32, beyond_at: f32, crushed_at: f32, judge: f32,
    // `visualize` 1 colors light by its stop; `marks` draws the clipping warning into
    // the window's master (1 its light, 2 its shadows). Colors are packed as
    // `unpack4x8unorm` reads them: `rendered::HdrLight`'s, `HDR_STOP_COLORS` 0–3, and
    // `ClipOverlay::SHADOW_COLOR`.
    visualize: u32, marks: u32, within: u32, beyond: u32,
    stop0: u32, stop1: u32, stop2: u32, stop3: u32,
    shadow: u32, pad1: u32, pad2: u32, pad3: u32,
};
@group(0) @binding(0) var<storage, read_write> pixels: array<f32>;
@group(0) @binding(1) var<storage, read_write> scratch: array<f32>;
@group(0) @binding(2) var<storage, read> weights: array<f32>;
@group(0) @binding(3) var<uniform> p: Params;
@group(0) @binding(4) var shown: texture_storage_2d<rgba16float, write>;
// The developed samples' positions, as `develop.wgsl` reads them: below `OUTSIDE`
// where there is no photo.
@group(0) @binding(5) var<storage, read> positions: array<f32>;
@group(0) @binding(6) var view_out: texture_storage_2d<rgba8unorm, write>;
const OUTSIDE: f32 = -1e38;

fn rgb(i: u32) -> vec3<f32> {
    return vec3(pixels[3u * i], pixels[3u * i + 1u], pixels[3u * i + 2u]);
}
// `OutputSpace::ProPhoto`'s luminance, which the master sharpens with.
fn luminance(v: vec3<f32>) -> f32 {
    return 0.28807113 * v.r + 0.7118432 * v.g + 0.000085654 * v.b;
}
fn srgb_encode(v: f32) -> f32 {
    if v <= 0.0031308 {
        return v * 12.92;
    }
    return 1.055 * pow(v, 1.0 / 2.4) - 0.055;
}
fn srgb_decode(v: f32) -> f32 {
    if v <= 0.04045 {
        return v / 12.92;
    }
    return pow((v + 0.055) / 1.055, 2.4);
}
// `color::hdr_output::roll_off`: at most `peak`, unchanged below 97% of it.
fn roll_off(v: f32, peak: f32) -> f32 {
    let knee = 0.97 * peak;
    if !(v == v) {
        return 0.0;
    }
    if v <= knee {
        return v;
    }
    let room = peak - knee;
    return peak - room * exp(-(v - knee) / room);
}
// The highlights' threshold view of a pixel of the master after the limit, as
// `threshold::view_hdr` judges its brightest channel (`rendered::HdrLight`, or Visualize
// HDR's stop): encoded sRGB, with `a` 1 where light above white is marked, else 0.
fn hdr_mark(master: vec3<f32>) -> vec4<f32> {
    let top = max(max(master.r, master.g), master.b);
    if !(top > 1.0) {
        return vec4(0.0);
    }
    var color = p.within;
    if p.visualize != 0u {
        // `hdr_stop_color(top.log2()).unwrap_or(0)`, compared at the powers of two,
        // where the GPU's `log2` isn't exact.
        let stop = u32(top > 2.0) + u32(top > 4.0) + u32(top > 8.0);
        color = select(select(select(p.stop0, p.stop1, stop == 1u), p.stop2, stop == 2u), p.stop3, stop == 3u);
    } else if top > p.judge || top >= p.beyond_at {
        color = p.beyond;
    }
    return vec4(unpack4x8unorm(color).rgb, 1.0);
}
// Sharpening works on the sRGB-curve-encoded values; the present pass decodes them.
@compute @workgroup_size(16, 16)
fn encode(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height { return; }
    let i = 3u * (id.y * p.width + id.x);
    for (var c = 0u; c < 3u; c++) {
        pixels[i + c] = srgb_encode(max(pixels[i + c], 0.0));
    }
}
@compute @workgroup_size(16, 16)
fn blur_horizontal(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height { return; }
    var value = 0.0;
    for (var k = 0u; k <= 2u * p.radius; k++) {
        let x = u32(clamp(i32(id.x) + i32(k) - i32(p.radius), 0, i32(p.width) - 1));
        value += luminance(rgb(id.y * p.width + x)) * weights[k];
    }
    scratch[id.y * p.width + id.x] = value;
}
// `sharpening::Sharpener::delta`, as present.wgsl has it.
fn sharpen_delta(d: f32, amount: f32, threshold: f32, halo: f32, dark: f32) -> f32 {
    var mask = 1.0;
    if threshold != 0.0 { mask = clamp(abs(d) / threshold, 0.0, 1.0); }
    let k = amount * mask;
    let r = abs(d) / halo;
    let shaped = d / (1.0 + r * r * r);
    return k * select(shaped, shaped * dark, shaped < 0.0);
}
// `sharpening::Sharpener::shadow_taper` in sRGB-encoded HDR.
fn shadow_taper(blur: f32) -> f32 {
    let t = clamp((blur - 0.005) / (0.295 - 0.005), 0.0, 1.0);
    return t * t * (3.0 - 2.0 * t);
}
// `quality::sharpen_unbounded`: the detail added unclipped above white.
@compute @workgroup_size(16, 16)
fn sharpen(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.width || id.y >= p.height { return; }
    var blur = 0.0;
    for (var k = 0u; k <= 2u * p.radius; k++) {
        let y = u32(clamp(i32(id.y) + i32(k) - i32(p.radius), 0, i32(p.height) - 1));
        blur += scratch[y * p.width + id.x] * weights[k];
    }
    let i = id.y * p.width + id.x;
    let color = rgb(i);
    let d = luminance(color) - blur;
    let delta = sharpen_delta(d, p.amount, p.threshold, p.halo, p.dark) * shadow_taper(blur);
    let result = max(color + vec3(delta), vec3(0.0));
    pixels[3u * i] = result.r;
    pixels[3u * i + 1u] = result.g;
    pixels[3u * i + 2u] = result.b;
}
// The master's limit, then `extended_srgb`: linear sRGB primaries, negative where
// outside sRGB, each channel's magnitude held to the headroom, the sRGB curve
// mirrored below 0.
@compute @workgroup_size(16, 16)
fn present(@builtin(global_invocation_id) id: vec3<u32>) {
    if id.x >= p.crop_w || id.y >= p.crop_h { return; }
    var c = rgb((p.crop_y + id.y) * p.width + p.crop_x + id.x);
    if p.sharpen != 0u {
        c = vec3(srgb_decode(max(c.r, 0.0)), srgb_decode(max(c.g, 0.0)), srgb_decode(max(c.b, 0.0)));
    }
    c = vec3(roll_off(c.r, p.peak), roll_off(c.g, p.peak), roll_off(c.b, p.peak));
    let k = (p.crop_y + id.y) * p.width + p.crop_x + id.x;
    let outside = positions[2u * k] <= OUTSIDE;
    if p.master != 0u {
        // Each invocation reads and writes its own pixel only. Where the photo leaves
        // none (a transform's corners), `OUTSIDE` marks it on the grid the develop
        // pass sampled, which the read-back takes for `threshold::mark_outside`'s NaN
        // (WGSL has no NaN constant).
        if outside {
            c = vec3(OUTSIDE);
        }
        pixels[3u * k] = c.r;
        pixels[3u * k + 1u] = c.g;
        pixels[3u * k + 2u] = c.b;
        return;
    }
    if p.view != 0u {
        var judged = hdr_mark(c).rgb;
        if p.view == 2u {
            judged = select(vec3(0.0), vec3(1.0), c > vec3(p.crushed_at));
        }
        // No photo: unclipped, as `view_hdr` shows a pixel the master marks NaN.
        if outside {
            judged = vec3(f32(p.view == 2u));
        }
        textureStore(view_out, vec2(id.x, id.y), vec4(judged, 1.0));
        return;
    }
    // The clipping warning and Visualize HDR, as `rendered::hdr_clipping_mark` marks
    // a pixel: opaque, in place of the photo, as the CPU's overlay is drawn over it.
    if (p.marks != 0u || p.visualize != 0u) && !outside {
        var mark = vec4(0.0);
        if (p.marks & 1u) != 0u || p.visualize != 0u {
            mark = hdr_mark(c);
        }
        if mark.a == 0.0 && (p.marks & 2u) != 0u && all(c <= vec3(p.crushed_at)) {
            mark = vec4(unpack4x8unorm(p.shadow).rgb, 1.0);
        }
        if mark.a != 0.0 {
            textureStore(shown, vec2(id.x, id.y), vec4(mark.rgb, 1.0));
            return;
        }
    }
    let s = vec3(
        p.m00 * c.r + p.m01 * c.g + p.m02 * c.b,
        p.m10 * c.r + p.m11 * c.g + p.m12 * c.b,
        p.m20 * c.r + p.m21 * c.g + p.m22 * c.b,
    );
    var out = vec3(0.0);
    for (var k = 0; k < 3; k++) {
        let v = select(s[k], 0.0, !(s[k] == s[k]));
        out[k] = sign(v) * srgb_encode(roll_off(abs(v), p.headroom));
    }
    textureStore(shown, vec2(id.x, id.y), vec4(out, 1.0));
}
