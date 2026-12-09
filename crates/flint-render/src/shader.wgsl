// Flint PBR mesh shader: the vertex stage of a static mesh, over the shared
// surface (pbr_surface.wgsl, with lights.wgsl, light_bindings.wgsl,
// brdf.wgsl, shadows.wgsl, direct_light.wgsl, tonemap.wgsl and
// mesh_vertex.wgsl's products in front of it; `wgsl_sources::SCENE`).
// Cook-Torrance BRDF, metallic-roughness workflow.

struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;

    let world_pos = world_of(vec4<f32>(in.position, 1.0));
    out.clip_position = clip_of(world_pos);
    out.color = in.color;
    out.normal = world_normal_of(in.normal);
    out.world_pos = world_pos.xyz;
    out.uv = in.uv;

    return out;
}

// One copy of an instanced draw (#1824): `slot` is the copy's place in
// `instances`, from the pass's list of the copies it draws.
//FLINT_INSTANCE @vertex
//FLINT_INSTANCE fn vs_instanced(in: VertexInput, @location(4) slot: u32) -> VertexOutput {
//FLINT_INSTANCE     var out: VertexOutput;
//FLINT_INSTANCE
//FLINT_INSTANCE     let world_pos = instance_world_of(slot, vec4<f32>(in.position, 1.0));
//FLINT_INSTANCE     out.clip_position = clip_of(world_pos);
//FLINT_INSTANCE     out.color = in.color;
//FLINT_INSTANCE     out.normal = instance_world_normal_of(slot, in.normal);
//FLINT_INSTANCE     out.world_pos = world_pos.xyz;
//FLINT_INSTANCE     out.uv = in.uv;
//FLINT_INSTANCE
//FLINT_INSTANCE     return out;
//FLINT_INSTANCE }

// A copy that dithers away with distance (#1892, `lod.fade`): its band
// rides in its inverse transpose's last column, which no normal reads (they
// are taken with w = 0); how far through it the copy is, from its origin,
// is the same at every vertex. lod_fade.wgsl is in front of this module.
//FLINT_INSTANCE struct FadedOutput {
//FLINT_INSTANCE     @builtin(position) clip_position: vec4<f32>,
//FLINT_INSTANCE     @location(0) color: vec4<f32>,
//FLINT_INSTANCE     @location(1) normal: vec3<f32>,
//FLINT_INSTANCE     @location(2) world_pos: vec3<f32>,
//FLINT_INSTANCE     @location(3) uv: vec2<f32>,
//FLINT_INSTANCE     @location(4) @interpolate(flat) fade: f32,
//FLINT_INSTANCE };
//FLINT_INSTANCE
//FLINT_INSTANCE @vertex
//FLINT_INSTANCE fn vs_instanced_faded(in: VertexInput, @location(4) slot: u32) -> FadedOutput {
//FLINT_INSTANCE     var out: FadedOutput;
//FLINT_INSTANCE
//FLINT_INSTANCE     let world_pos = instance_world_of(slot, vec4<f32>(in.position, 1.0));
//FLINT_INSTANCE     out.clip_position = clip_of(world_pos);
//FLINT_INSTANCE     out.color = in.color;
//FLINT_INSTANCE     out.normal = instance_world_normal_of(slot, in.normal);
//FLINT_INSTANCE     out.world_pos = world_pos.xyz;
//FLINT_INSTANCE     out.uv = in.uv;
//FLINT_INSTANCE     let origin = instances[slot].model[3].xyz;
//FLINT_INSTANCE     let band = instances[slot].model_inv_transpose[3].xy;
//FLINT_INSTANCE     out.fade = lod_fade_amount(length(origin - transform.camera_pos), band);
//FLINT_INSTANCE
//FLINT_INSTANCE     return out;
//FLINT_INSTANCE }
//FLINT_INSTANCE
//FLINT_INSTANCE @fragment
//FLINT_INSTANCE fn fs_faded(input: FadedOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
//FLINT_INSTANCE     // The impostor takes the pixels this leaves (lod_fade.wgsl)
//FLINT_INSTANCE     if (lod_dither(input.clip_position.xy) < input.fade) {
//FLINT_INSTANCE         discard;
//FLINT_INSTANCE     }
//FLINT_INSTANCE     var v: VertexOutput;
//FLINT_INSTANCE     v.clip_position = input.clip_position;
//FLINT_INSTANCE     v.color = input.color;
//FLINT_INSTANCE     v.normal = input.normal;
//FLINT_INSTANCE     v.world_pos = input.world_pos;
//FLINT_INSTANCE     v.uv = input.uv;
//FLINT_INSTANCE     return shade(facing(v, front));
//FLINT_INSTANCE }

@fragment
fn fs_main(input: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(facing(input, front));
}
