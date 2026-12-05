// Full-screen triangle blit from a developed preview texture (Rgba8Unorm SDR or
// Rgba16Float extended sRGB HDR) into either a CAMetalLayer drawable or an
// offscreen Rgba8Unorm snapshot render target.
//
// Pass-through encoding:
// - SDR textures (`present.wgsl`) hold 8-bit sRGB (or device RGB when a
//   MonitorLut is baked in) and target a Bgra8Unorm surface tagged
//   kCGColorSpaceSRGB (or nil for device RGB).
// - HDR textures (`present_hdr.wgsl`) hold extended sRGB half floats
//   (gamma-encoded, signed, values > 1.0 above SDR white) and target an
//   Rgba16Float surface tagged kCGColorSpaceExtendedSRGB with
//   wantsExtendedDynamicRangeContent = true.

struct BlitParams {
    // Fraction of viewport covered by the fitted image in NDC (<= 1.0).
    scale_x: f32,
    scale_y: f32,
    // Background matte value in the surface's encoding (Tone::DEEP = 15/255).
    matte: f32,
    _pad: f32,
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
    let u = (ndc.x / max(params.scale_x, 1e-4)) * 0.5 + 0.5;
    let v = (-ndc.y / max(params.scale_y, 1e-4)) * 0.5 + 0.5;
    var out: VsOut;
    out.pos = vec4<f32>(ndc, 0.0, 1.0);
    out.uv = vec2<f32>(u, v);
    return out;
}

@fragment
fn fs_main(in: VsOut) -> @location(0) vec4<f32> {
    if in.uv.x < 0.0 || in.uv.x > 1.0 || in.uv.y < 0.0 || in.uv.y > 1.0 {
        return vec4<f32>(params.matte, params.matte, params.matte, 1.0);
    }
    return textureSample(src_tex, src_sampler, in.uv);
}
