// The rig package's skinned mesh fragment stages (#1744), over the core's
// skinned vertex stage (`wgsl::SKINNED_VERTEX`, `vs_skinned`) and the same
// surface as shader.wgsl (pbr_surface.wgsl, mesh_vertex.wgsl and the
// lighting files): `render::pipeline::source()` composes them in the order
// flint-render's own skinned shader had them, so its pixels are the same.

@fragment
fn fs_skinned(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    return shade(facing(in, front));
}

// A living prop's echo that may only add light (`[living] echo_blend =
// "lighten"`): its colour premultiplied by its opacity, for a max blend, so a
// pixel ends as the brighter of what was there and the echo's share of light.
@fragment
fn fs_skinned_lighten(in: VertexOutput, @builtin(front_facing) front: bool) -> @location(0) vec4<f32> {
    let c = shade(facing(in, front));
    return vec4<f32>(c.rgb * c.a, c.a);
}
