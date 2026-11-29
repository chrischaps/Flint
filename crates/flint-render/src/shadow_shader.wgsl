// Shadow map depth-only shader
// Renders geometry from light perspective for shadow mapping.
// Includes a skinned variant that applies bone matrices before world transform
// (skinning.wgsl's `skin_transform`, put in front by `wgsl_sources::SHADOW`).

// One draw's (shadow::ShadowDrawUniforms); the cascades' are lights.wgsl's
struct ShadowDrawUniforms {
    light_view_proj: mat4x4<f32>,
    model: mat4x4<f32>,
};

@group(0) @binding(0)
var<uniform> shadow: ShadowDrawUniforms;

// Bind group 1: Bone matrices for skinned shadow pass
@group(1) @binding(0)
var<storage, read> bone_matrices: array<mat4x4<f32>>;

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

struct SkinnedVertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
    @location(4) joint_indices: vec4<u32>,
    @location(5) joint_weights: vec4<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
};

@vertex
fn vs_shadow(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    let world_pos = shadow.model * vec4<f32>(in.position, 1.0);
    out.clip_position = shadow.light_view_proj * world_pos;
    return out;
}

// Every copy of an instanced draw (#1824), one slot of `instances` each
// (`instancing::InstanceGpu`): `shadow.light_view_proj` is the view's, its
// `model` unread. A module built with the `//FLINT_INSTANCE ` prefix cut
// (`wgsl_sources::instanced`), as mesh_vertex.wgsl's copies are.
//FLINT_INSTANCE struct InstanceTransform {
//FLINT_INSTANCE     model: mat4x4<f32>,
//FLINT_INSTANCE     model_inv_transpose: mat4x4<f32>,
//FLINT_INSTANCE };
//FLINT_INSTANCE
//FLINT_INSTANCE @group(0) @binding(1)
//FLINT_INSTANCE var<storage, read> instances: array<InstanceTransform>;
//FLINT_INSTANCE
//FLINT_INSTANCE @vertex
//FLINT_INSTANCE fn vs_shadow_instanced(in: VertexInput, @location(4) slot: u32) -> VertexOutput {
//FLINT_INSTANCE     var out: VertexOutput;
//FLINT_INSTANCE     let world_pos = instances[slot].model * vec4<f32>(in.position, 1.0);
//FLINT_INSTANCE     out.clip_position = shadow.light_view_proj * world_pos;
//FLINT_INSTANCE     return out;
//FLINT_INSTANCE }

@vertex
fn vs_skinned_shadow(in: SkinnedVertexInput) -> VertexOutput {
    var out: VertexOutput;
    let skin_mat = skin_transform(in.joint_indices, in.joint_weights);
    let skinned_pos = skin_mat * vec4<f32>(in.position, 1.0);
    let world_pos = shadow.model * skinned_pos;
    out.clip_position = shadow.light_view_proj * world_pos;
    return out;
}
