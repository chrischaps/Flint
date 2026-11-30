// The style albedo's stage (#869; ADR 0141 section 7, #1914): the surface's
// own colour, before any light reaches it, for a style that wants the light
// alone (the pencil's `tone = "light"` divides the picture by it). Alpha 1
// says a surface was drawn here; the target clears to 0.
//
// It is the style frame's, written once: a module that composes it names
// its fragment input `VertexOutput` and answers one question of a fragment,
//
//   fn albedo_of(in: VertexOutput) -> vec3<f32>   its base colour, unlit
//
// (the core's meshes: `pbr_surface.wgsl`), and this stage draws the albedo
// from it, held to [0, 1].
@fragment
fn fs_albedo(in: VertexOutput) -> @location(0) vec4<f32> {
    return vec4<f32>(clamp(albedo_of(in), vec3<f32>(0.0), vec3<f32>(1.0)), 1.0);
}
