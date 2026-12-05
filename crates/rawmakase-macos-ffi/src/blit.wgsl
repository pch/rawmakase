// Full-screen triangle blit from a developed preview texture (Rgba8Unorm SDR or
// Rgba16Float extended sRGB HDR) into either a CAMetalLayer drawable or an
// offscreen Rgba8Unorm snapshot render target.
//
// Supports arbitrary fitted or zoomed/panned NDC rectangles (`min_x..max_x`,
// `min_y..max_y` in standard NDC where +Y is up) as well as 100% region overlay
// compositing (`clip_to_rect == 1` discards outside [0..1] UV so the fitted
// whole-photo base layer stays visible around the region).

struct BlitParams {
    // NDC bounds of the textured quad (min_x, min_y, max_x, max_y).
    rect: vec4<f32>,
    // Background matte value in the surface's encoding (Tone::DEEP = 15/255).
    matte: f32,
    // 0 = fill matte outside quad (base layer), 1 = discard outside quad (region overlay).
    clip_to_rect: u32,
    _pad0: u32,
    _pad1: u32,
};

@group(0) @binding(0) var src_tex: texture_2d<f32>;
@group(0) @binding(1) var src_sampler: sampler;
@group(0) @binding(2) var<uniform> params: BlitParams;

struct VsOut {
    @builtin(position) pos: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_main(@builtin(vertex_index) idx: u32) -> VsOut {
    var p = array<vec2<f32>, 3>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(3.0, -1.0),
        vec2<f32>(-1.0, 3.0),
    );
    let ndc = p[idx];
    let w = max(params.rect.z - params.rect.x, 1e-5);
    let h = max(params.rect.w - params.rect.y, 1e-5);
    let u = (ndc.x - params.rect.x) / w;
    let v = (params.rect.w - ndc.y) / h;
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = vec2<f32>(u, v);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if in.uv.x < 0.0 || in.uv.x > 1.0 || in.uv.y < 0.0 || in.uv.y > 1.0 {
        if params.clip_to_rect != 0u {
            discard;
        }
        return vec4<f32>(params.matte, params.matte, params.matte, 1.0);
    }
    return textureSampleLevel(src_tex, src_sampler, in.uv, 0.0);
}
