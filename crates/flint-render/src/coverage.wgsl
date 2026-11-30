// The veils' fragment stages (#290, #513; ADR 0141 section 7, #1914): what
// every kind that covers what is behind it draws into the style veil and the
// fog veil, the core's meshes and a feature whose draws answer
// `Coverage::Own` alike. It is the style frame's, written once, so what a
// veil pixel means is the core's.
//
// A module that composes it (with `fog_veil.wgsl`'s texels) names its
// fragment input `VertexOutput`, with `@builtin(position) clip_position`,
// and answers two questions of a fragment, each held to [0, 1]:
//
//   fn coverage_of(in: VertexOutput) -> f32
//       how much of what is behind it this fragment hides
//   fn light_coverage_of(in: VertexOutput) -> f32
//       the same, where it is drawn so it only adds light (additive)
//
// The core's meshes answer them in `pbr_surface.wgsl`, the particles in
// their package's shader. These stages draw both veils from the answers.

// The style veil's texel: "over" blended (premultiplied, red only) into the
// R8Unorm veil the style mask reads, so glass or fire in front of a styled
// entity takes its share of the pixel back from the style.
fn style_veil_texel(coverage: f32) -> vec4<f32> {
    let c = clamp(coverage, 0.0, 1.0);
    return vec4<f32>(c, c, c, c);
}

// The style veil of a fragment that covers what's behind it
@fragment
fn fs_veil(in: VertexOutput) -> @location(0) vec4<f32> {
    return style_veil_texel(coverage_of(in));
}

// The style veil of a fragment that only adds light
@fragment
fn fs_veil_light(in: VertexOutput) -> @location(0) vec4<f32> {
    return style_veil_texel(light_coverage_of(in));
}

// The fog veil of a fragment that covers what's behind it: its weight and
// its own depth, as `fog_veil.wgsl` lays them out
@fragment
fn fs_fog_veil(in: VertexOutput) -> @location(0) vec4<f32> {
    return fog_veil_texel(coverage_of(in), in.clip_position.z);
}

// The fog veil of a fragment that only adds light: it weighs in where it is
// and hides nothing behind it
@fragment
fn fs_fog_veil_light(in: VertexOutput) -> @location(0) vec4<f32> {
    return fog_veil_light_texel(light_coverage_of(in), in.clip_position.z);
}
