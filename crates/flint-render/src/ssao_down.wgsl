// SSAO's depth at half resolution (#1976). On a plane the depth after the
// projection is affine in the screen, so the mean of the four texels a
// half texel covers is the plane's depth at its centre, exactly: what the
// SSAO pass reconstructs its position at. The nearest of the four would
// put every slope a little in front of itself, and the pass would find it
// occluding itself (the ground darkened). Where the four aren't one plane,
// or span a step in depth (an edge), the nearest is kept, so a thin thing
// in front isn't lost between them. Read with textureLoad: the layout's
// sampler (SSAO's depth group) is never used here.

struct DownParams {
    inv_projection: mat4x4<f32>,
};

@group(0) @binding(0)
var depth_texture: texture_2d<f32>;

@group(1) @binding(0)
var<uniform> params: DownParams;

struct VsOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_ssao_down(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);

    var out: VsOut;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

// The distance in front of the camera at a depth
fn distance_at(depth: f32) -> f32 {
    let v = params.inv_projection * vec4<f32>(0.0, 0.0, depth, 1.0);
    return abs(v.z / v.w);
}

@fragment
fn fs_ssao_down(in: VsOut) -> @location(0) f32 {
    let last = vec2<i32>(textureDimensions(depth_texture)) - vec2<i32>(1);
    let at = vec2<i32>(in.position.xy) * 2;
    let a = textureLoad(depth_texture, min(at, last), 0).r;
    let b = textureLoad(depth_texture, min(at + vec2<i32>(1, 0), last), 0).r;
    let c = textureLoad(depth_texture, min(at + vec2<i32>(0, 1), last), 0).r;
    let d = textureLoad(depth_texture, min(at + vec2<i32>(1, 1), last), 0).r;
    let lo = min(min(a, b), min(c, d));
    let hi = max(max(a, b), max(c, d));
    // All sky: the clear value, as the pass tests it
    if (lo >= 1.0) {
        return 1.0;
    }
    // One plane: the diagonals' sums agree
    let plane = abs((a + d) - (b + c)) <= 0.125 * (hi - lo) + 1.0e-7;
    // No step: the farthest under half again as far as the nearest
    let near = distance_at(lo);
    let step = hi >= 1.0 || distance_at(hi) > 1.5 * near;
    if (plane && !step) {
        return (a + b + c + d) * 0.25;
    }
    return lo;
}
