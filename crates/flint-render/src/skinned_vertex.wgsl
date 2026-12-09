// A skinned mesh's vertex stage: GPU vertex skinning through bone matrices
// (skinning.wgsl's `skin_transform`), into the same `VertexOutput` as
// shader.wgsl's `vs_main`. The core's, since every pass's skinned variant
// redraws through it (ADR 0141 section 4): the veils (`wgsl_sources::SKINNED`)
// and, with its fragment stages after it, the rig package's skinned
// pipelines (#1744).

// Bind group 3: Bone matrices (storage buffer for arbitrary bone counts)
@group(3) @binding(0)
var<storage, read> bone_matrices: array<mat4x4<f32>>;

struct SkinnedVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
};

@vertex
fn vs_skinned(in: SkinnedVertexInput) -> VertexOutput {
    var out: VertexOutput;

    let skin_mat = skin_transform(in.joint_indices, in.joint_weights);
    let skinned_pos = skin_mat * vec4<f32>(in.position, 1.0);
    let skinned_normal = normalize((skin_mat * vec4<f32>(in.normal, 0.0)).xyz);

    let world_pos = world_of(skinned_pos);
    out.clip_position = clip_of(world_pos);
    out.color = in.color;
    out.normal = world_normal_of(skinned_normal);
    out.world_pos = world_pos.xyz;
    out.uv = in.uv;

    return out;
}
