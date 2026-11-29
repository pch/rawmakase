// The panorama stitch's pixels on the GPU, one camera per dispatch: each
// canvas pixel of the band adds the camera's sample there, weighted by the
// camera's share of the canvas (`seams`) and times the place's gain, to its
// running sum (rgb) and total weight (a). The same steps as
// `render::band_cpu`, in 32-bit floats.

struct Params {
    // canvas width, the band's first row, its rows, the projection
    // (0 spherical, 1 cylindrical, 2 perspective)
    a: vec4<u32>,
    // the canvas's origin (x, y), the focal length, the gain
    b: vec4<f32>,
    // the distortion k0, k1, the radius it is measured in, the clockwise
    // quarter turns from decoded to upright
    c: vec4<f32>,
    // the region's top left and size in the frame as decoded
    d: vec4<i32>,
    // the frame's upright width and height, and the distance from its centre
    // (pixels, undistorted) past which the distortion folds back
    e: vec4<f32>,
    // the camera's rotation, row by row
    r0: vec4<f32>,
    r1: vec4<f32>,
    r2: vec4<f32>,
    // the share cells' box: first cell and size, in cells
    f: vec4<i32>,
}

@group(0) @binding(0) var<uniform> params: Params;
// The region's pixels, three samples each, row by row.
@group(0) @binding(1) var<storage, read> region: array<f32>;
@group(0) @binding(2) var<storage, read_write> sums: array<vec4<f32>>;
// The camera's share of the canvas on the seam grid, the cells the band
// needs, row by row.
@group(0) @binding(3) var<storage, read> share: array<f32>;

// `seams::SCALE` and `seams::FALLBACK`.
const SCALE: f32 = 8.0;
const FALLBACK: f32 = 1e-3;

fn cell(x: i32, y: i32) -> f32 {
    let i = x - params.f.x;
    let j = y - params.f.y;
    if i < 0 || j < 0 || i >= params.f.z || j >= params.f.w {
        return 0.0;
    }
    return share[u32(j * params.f.z + i)];
}

// The share at a canvas position, bilinearly between the cells' centres.
fn share_at(p: vec2<f32>) -> f32 {
    let u = p / SCALE - vec2<f32>(0.5);
    let f = floor(u);
    let t = u - f;
    let i = i32(f.x);
    let j = i32(f.y);
    let top = mix(cell(i, j), cell(i + 1, j), t.x);
    let bottom = mix(cell(i, j + 1), cell(i + 1, j + 1), t.x);
    return mix(top, bottom, t.y);
}

const PI_2: f32 = 1.5707963267948966;

// The direction a point of the projection shows, or w = 0 where none.
fn inverse(p: vec2<f32>, f: f32, projection: u32) -> vec4<f32> {
    let a = p.x / f;
    let b = p.y / f;
    if projection == 0u {
        if abs(b) > PI_2 {
            return vec4<f32>(0.0);
        }
        return vec4<f32>(cos(b) * sin(a), sin(b), cos(b) * cos(a), 1.0);
    }
    if projection == 1u {
        return vec4<f32>(normalize(vec3<f32>(sin(a), b, cos(a))), 1.0);
    }
    return vec4<f32>(normalize(vec3<f32>(a, b, 1.0)), 1.0);
}

fn distort(u: vec2<f32>) -> vec2<f32> {
    let r2 = dot(u, u) / (params.c.z * params.c.z);
    return u * (1.0 + params.c.x * r2 + params.c.y * r2 * r2);
}

// An upright position in the frame as decoded.
fn decoded(p: vec2<f32>) -> vec2<f32> {
    var cw = params.e.x;
    var ch = params.e.y;
    var q = p;
    let turns = u32(params.c.w + 0.5) % 4u;
    for (var i = 0u; i < turns; i = i + 1u) {
        q = vec2<f32>(q.y, cw - 1.0 - q.x);
        let t = cw;
        cw = ch;
        ch = t;
    }
    return q;
}

fn catmull_rom(t: f32) -> vec4<f32> {
    let t2 = t * t;
    let t3 = t2 * t;
    return 0.5 * vec4<f32>(
        -t3 + 2.0 * t2 - t,
        3.0 * t3 - 5.0 * t2 + 2.0,
        -3.0 * t3 + 4.0 * t2 + t,
        t3 - t2,
    );
}

fn pixel(x: i32, y: i32) -> vec3<f32> {
    let i = u32(y * params.d.z + x) * 3u;
    return vec3<f32>(region[i], region[i + 1u], region[i + 2u]);
}

@compute @workgroup_size(16, 16)
fn main(@builtin(global_invocation_id) id: vec3<u32>) {
    let width = params.a.x;
    if id.x >= width || id.y >= params.a.z {
        return;
    }
    let at = vec2<f32>(f32(id.x) + 0.5, f32(params.a.y + id.y) + 0.5);
    let p = vec2<f32>(params.b.x, params.b.y) + at;
    let d = inverse(p, params.b.z, params.a.w);
    if d.w == 0.0 {
        return;
    }
    let c = vec3<f32>(dot(params.r0.xyz, d.xyz), dot(params.r1.xyz, d.xyz), dot(params.r2.xyz, d.xyz));
    if c.z <= 1e-9 {
        return;
    }
    let f = params.b.z;
    let undistorted = vec2<f32>(f * c.x / c.z, f * c.y / c.z);
    if length(undistorted) >= params.e.z {
        return;
    }
    let u = distort(undistorted);
    let size = params.e.xy;
    let q = u + size / 2.0 - vec2<f32>(0.5);
    // Feathering: the product of the distances from the frame's edges, each
    // over half the frame.
    let wx = max(min(q.x + 0.5, size.x - 0.5 - q.x) / (size.x / 2.0), 0.0);
    let wy = max(min(q.y + 0.5, size.y - 0.5 - q.y) / (size.y / 2.0), 0.0);
    let feather = wx * wy;
    if feather <= 0.0 {
        return;
    }
    let w = share_at(at) + FALLBACK * feather;
    let s = decoded(q);
    let fx = floor(s.x);
    let fy = floor(s.y);
    let x0 = i32(fx) - 1 - params.d.x;
    let y0 = i32(fy) - 1 - params.d.y;
    if x0 < 0 || y0 < 0 || x0 + 4 > params.d.z || y0 + 4 > params.d.w {
        return;
    }
    let kx = catmull_rom(s.x - fx);
    let ky = catmull_rom(s.y - fy);
    var v = vec3<f32>(0.0);
    for (var j = 0; j < 4; j = j + 1) {
        let row = kx.x * pixel(x0, y0 + j)
            + kx.y * pixel(x0 + 1, y0 + j)
            + kx.z * pixel(x0 + 2, y0 + j)
            + kx.w * pixel(x0 + 3, y0 + j);
        v = v + ky[j] * row;
    }
    v = max(v, vec3<f32>(0.0));
    let i = id.y * width + id.x;
    sums[i] = sums[i] + vec4<f32>(w * params.b.w * v, w);
}
