// SSAO brought back up from half resolution (#1976). Each full-resolution
// pixel blends the four half-resolution texels around it, bilinear, each
// weighed by how near its depth is to the pixel's own, so the occlusion of
// a wall doesn't bleed onto the ground in front of it. When none is near
// (a pixel on a thin edge) it takes the one nearest in depth.

struct UpParams {
    inv_projection: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> params: UpParams;

// The full-resolution depth (SSAO's depth group; its sampler unread)
@group(1) @binding(0)
var depth_texture: texture_2d<f32>;

@group(2) @binding(0)
var half_depth: texture_2d<f32>;
@group(2) @binding(1)
var half_ao: texture_2d<f32>;

struct VsOut {
    @builtin(position) position: vec4<f32>,
};

@vertex
fn vs_ssao_up(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);

    var out: VsOut;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    return out;
}

// View-space depth (negative in front): z and w of the inverse projection
// depend on the depth alone, for a perspective or an orthographic camera
fn view_z(depth: f32) -> f32 {
    let v = params.inv_projection * vec4<f32>(0.0, 0.0, depth, 1.0);
    return v.z / v.w;
}

// How sharply a depth difference (a share of the pixel's own depth) turns
// a texel away: 5% leaves it about a fifth of its weight
const DEPTH_FALLOFF: f32 = 32.0;

@fragment
fn fs_ssao_up(in: VsOut) -> @location(0) f32 {
    let p = vec2<i32>(in.position.xy);
    let depth = textureLoad(depth_texture, p, 0).r;
    // The sky, as the full pass leaves it
    if (depth >= 1.0) {
        return 1.0;
    }
    let z = view_z(depth);

    // The pixel's centre in half-resolution texels, from the texel centres
    let hp = in.position.xy * 0.5 - vec2<f32>(0.5);
    let base = vec2<i32>(floor(hp));
    let f = hp - floor(hp);
    let last = vec2<i32>(textureDimensions(half_ao)) - vec2<i32>(1);

    var sum = 0.0;
    var weight = 0.0;
    var nearest_ao = 1.0;
    var nearest_dz = 3.0e38;
    // A constant bound: every built-in loop must end (#944)
    for (var i = 0; i < 4; i++) {
        let o = vec2<i32>(i & 1, i >> 1u);
        let q = clamp(base + o, vec2<i32>(0), last);
        let ao = textureLoad(half_ao, q, 0).r;
        let dz = abs(view_z(textureLoad(half_depth, q, 0).r) - z) / max(abs(z), 1.0e-4);
        let wx = select(1.0 - f.x, f.x, o.x == 1);
        let wy = select(1.0 - f.y, f.y, o.y == 1);
        let w = wx * wy * exp(-dz * DEPTH_FALLOFF);
        sum += ao * w;
        weight += w;
        if (dz < nearest_dz) {
            nearest_dz = dz;
            nearest_ao = ao;
        }
    }
    if (weight < 1.0e-3) {
        return nearest_ao;
    }
    return sum / weight;
}
