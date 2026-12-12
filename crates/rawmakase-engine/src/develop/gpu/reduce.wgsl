// Box reduction of a presented image, for the Navigator, library thumbnails and
// vectorscope. Samples 2x2 blocks with hardware bilinear filtering so each fetch
// averages up to four source texels at exact box weight.
@group(0) @binding(0) var source: texture_2d<f32>;
@group(0) @binding(1) var reduced: texture_storage_2d<rgba8unorm, write>;
@group(0) @binding(2) var linear_sampler: sampler;
@compute @workgroup_size(16, 16)
fn reduce(@builtin(global_invocation_id) id: vec3<u32>) {
    let from_size = textureDimensions(source);
    let to_size = textureDimensions(reduced);
    if id.x >= to_size.x || id.y >= to_size.y { return; }
    let x0 = id.x * from_size.x / to_size.x;
    let x1 = max((id.x + 1u) * from_size.x / to_size.x, x0 + 1u);
    let y0 = id.y * from_size.y / to_size.y;
    let y1 = max((id.y + 1u) * from_size.y / to_size.y, y0 + 1u);
    let inv = vec2<f32>(1.0) / vec2<f32>(from_size);
    var sum = vec4(0.0);
    var y = y0;
    while y < y1 {
        let dy = min(2u, y1 - y);
        let cy = (f32(y) + f32(dy) * 0.5) * inv.y;
        var x = x0;
        while x < x1 {
            let dx = min(2u, x1 - x);
            let cx = (f32(x) + f32(dx) * 0.5) * inv.x;
            sum += textureSampleLevel(source, linear_sampler, vec2(cx, cy), 0.0) * f32(dx * dy);
            x += 2u;
        }
        y += 2u;
    }
    textureStore(reduced, vec2(id.x, id.y), sum / f32((x1 - x0) * (y1 - y0)));
}
