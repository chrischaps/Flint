// A sprite skinned to bones (#1625, ADR 0141 section 16): each vertex of
// its grid posed by its two bones (the core's `skin_transform`, over this
// mesh's palette), then drawn as a 2D sprite is: at its layer's depth,
// textured, tinted, its clear texels discarded.

struct View2d {
    view_proj: mat4x4<f32>,
};

struct Mesh {
    tint: vec4<f32>,
    // x = the layer's depth (layer * 0.01)
    depth: vec4<f32>,
};

@group(0) @binding(0) var<uniform> view: View2d;

// Each bone's matrix from the mesh's bind frame to the world
@group(1) @binding(0) var<uniform> bone_matrices: array<mat4x4<f32>, 16>;
@group(1) @binding(1) var<uniform> mesh: Mesh;

@group(2) @binding(0) var mesh_texture: texture_2d<f32>;
@group(2) @binding(1) var mesh_sampler: sampler;

struct DeformIn {
    @location(0) position: vec2<f32>,
    @location(1) uv: vec2<f32>,
    @location(2) joints: vec4<u32>,
    @location(3) weights: vec4<f32>,
};

struct DeformOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_deform(in: DeformIn) -> DeformOut {
    let skin = skin_transform(in.joints, in.weights);
    let world = skin * vec4<f32>(in.position, 0.0, 1.0);
    var out: DeformOut;
    out.clip_position = view.view_proj * vec4<f32>(world.xy, mesh.depth.x, 1.0);
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_deform(in: DeformOut) -> @location(0) vec4<f32> {
    let color = textureSample(mesh_texture, mesh_sampler, in.uv) * mesh.tint;
    if color.a < 0.01 {
        discard;
    }
    return color;
}
