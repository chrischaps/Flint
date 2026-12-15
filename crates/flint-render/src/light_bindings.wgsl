// Bind group 2, the light group, as every lit shader binds it (#738): the
// lights, the shadow map array (the sun's cascades in layers 0-2, the casting
// spot's map in layer 3) with its comparison sampler, and the shadow
// uniforms. `scene_renderer/lights.rs` builds the group the scene's shaders
// take; the volumetric pass builds its own over the same slots. Needs
// `lights.wgsl`. The PBR surface adds `material_sampler` at binding 4.

@group(2) @binding(0)
var<uniform> lights: LightUniforms;

@group(2) @binding(1)
var shadow_maps: texture_depth_2d_array;
@group(2) @binding(2)
var shadow_sampler: sampler_comparison;

@group(2) @binding(3)
var<uniform> shadow: ShadowUniforms;

// What is left of light that has gone `metres` through the scene's water:
// all of it where the scene has none (`water.rgb` = 0), exactly: a uniform
// branch, so no driver's exp(-0) can move a dry scene's pixel.
fn water_reach(metres: f32) -> vec3<f32> {
    if (all(lights.water.rgb == vec3<f32>(0.0))) {
        return vec3<f32>(1.0);
    }
    return exp(-lights.water.rgb * max(metres, 0.0));
}

// Caustics: the net of bright lines a rippled surface throws on what lies
// under it, as a multiplier on the sun's light whose mean is 1.
//
// The surface is seven ripples, each bent a little by a slower one across
// it. Light through a ripple lands displaced by the surface's slope, and
// is brightest where neighbouring rays land together: where the Jacobian of
// that displacement, 1 + the surface's curvature, comes to nothing. Its
// determinant has a closed form for a sum of sines, so the net costs
// fourteen sines and no texture. `at` is a place across the light (the
// longest ripple is 1.6 units), `phase` the ripples' clock and `blur` what
// keeps a line from being infinitely thin (0.05 = sharp, 0.5 = soft).
fn water_caustic_net(at: vec2<f32>, phase: f32, blur: f32) -> f32 {
    var hxx = 0.0;
    var hyy = 0.0;
    var hxy = 0.0;
    for (var n = 0; n < 7; n = n + 1) {
        let f = f32(n);
        // The golden angle apart: no two ripples run alike, and the net
        // never repeats
        let turn = f * 2.39996323;
        let d = vec2<f32>(cos(turn), sin(turn));
        let k = 6.2831853 * (0.62 + 0.23 * f);
        let bend = 0.9 * sin(dot(at, vec2<f32>(-d.y, d.x)) * k * 0.41 + phase * 0.37 + f);
        let s = sin(dot(at, d) * k + phase * (0.7 + 0.13 * f) + f * 1.9 + bend);
        hxx = hxx + s * d.x * d.x;
        hyy = hyy + s * d.y * d.y;
        hxy = hxy + s * d.x * d.y;
    }
    // Past the surface's focal depth, where the lines have crossed and
    // stand as a net
    let c = 0.84;
    let det = (1.0 + c * hxx) * (1.0 + c * hyy) - c * c * hxy * hxy;
    // The second factor is the first's mean, measured, turned over
    return min(1.0 / (abs(det) + blur), 8.0) * (0.42 + 1.55 * blur);
}

// A sun's light at `world_pos` when the scene is under water: what the
// water above took from it on the way down, and the caustics its surface
// throws. `L` points toward the sun. `caustics` is how much of the net it
// carries, 0 to 1: a sun's shadow factor where it has cascades (so the net
// softens and fades through the penumbra instead of running sharp up to
// the shadow's edge, #2318), 1 where it has none, 0 for a surface that is
// the water (the ocean takes only the tint). All of the light where the
// scene has no water surface or the point is above it.
fn water_sun(world_pos: vec3<f32>, L: vec3<f32>, caustics: f32) -> vec3<f32> {
    if (lights.water_flags.x < 0.5) {
        return vec3<f32>(1.0);
    }
    let depth = lights.water.w - world_pos.y;
    if (depth <= 0.0) {
        return vec3<f32>(1.0);
    }
    var light = water_reach(depth / max(L.y, 0.2));
    if (caustics > 0.0 && lights.caustics.x > 0.0) {
        // Across the light: two axes square to the way it travels, so the
        // net lies on a floor and runs down a wall alike, and a shaft in
        // the water keeps its place in it all the way down
        let helper = select(vec3<f32>(0.0, 0.0, 1.0), vec3<f32>(1.0, 0.0, 0.0), abs(L.x) < 0.9);
        let u = normalize(cross(L, helper));
        let v = cross(L, u);
        let across = vec2<f32>(dot(world_pos, u), dot(world_pos, v)) * lights.caustics.y;
        // Sharp under the surface, softer and fainter with depth; nothing
        // in the first hand's width, where the surface itself would be
        let deep = depth / (depth + max(lights.caustics.w, 0.01));
        let lit = saturate(caustics);
        let strength = lights.caustics.x * saturate(depth * 4.0) * (1.0 - deep) * lit;
        let net = water_caustic_net(across, lights.caustics.z, 0.05 + 0.5 * deep + 0.5 * (1.0 - lit));
        light = light * mix(1.0, net, saturate(strength));
    }
    return light;
}
