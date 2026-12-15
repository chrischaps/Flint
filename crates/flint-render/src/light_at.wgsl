// The light arriving at a point that has no surface (#2314): what a particle
// takes at its centre, where a mesh asks `direct_light` with a normal. The
// ambient hemisphere's mean, each directional (the first through the sun's
// cascades), each point and spot light with its falloff and the spot's cone,
// and the casting spot's and point light's maps. Each light gives what it
// would give a white Lambert face turned toward it, radiance over PI, so a
// lit mote reads as bright as a white wall beside it. Under a scene's water
// (#2313) each light is what the water left of it, as `direct_light` has it.
//
// One tap a shadow, held two texels toward the light (a point has no normal
// to offset along), and only `textureSampleCompareLevel`: any stage may call
// it, and a vertex stage pays it once a corner. Needs `light_bindings.wgsl`,
// `brdf.wgsl` (`attenuation`, `spot_cone_factor`, `PI`) and `shadows.wgsl`
// (`SPOT_SHADOW_LAYER`, `POINT_SHADOW_LAYER`, `point_face`).

// One tap of a shadow layer; lit outside the map and past its far plane
fn light_at_tap(uv: vec2<f32>, layer: i32, depth: f32) -> f32 {
    if (any(uv < vec2<f32>(0.0)) || any(uv > vec2<f32>(1.0)) || depth >= 1.0) {
        return 1.0;
    }
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, layer, depth);
}

// The shadow map's texel in UV (0 = unset, the old 2048)
fn light_at_texel() -> f32 {
    return select(1.0 / 2048.0, shadow.cascade_splits.w, shadow.cascade_splits.w > 0.0);
}

// The sun's cascades, `view_depth` from the camera; `toward` the sun
fn light_at_sun_shadow(world_pos: vec3<f32>, view_depth: f32, toward: vec3<f32>) -> f32 {
    let far = shadow.cascade_splits.z;
    if (far <= 0.0 || view_depth > far) {
        return 1.0;
    }
    var cascade: i32 = 0;
    if (view_depth > shadow.cascade_splits.x) {
        cascade = 1;
    }
    if (view_depth > shadow.cascade_splits.y) {
        cascade = 2;
    }
    let m = shadow.cascade_view_proj[cascade];
    let row0_len = length(vec3<f32>(m[0].x, m[1].x, m[2].x));
    let texel_world = 2.0 * light_at_texel() / max(row0_len, 0.0001);
    let clip = m * vec4<f32>(world_pos + toward * texel_world * 2.0, 1.0);
    let proj = clip.xyz / clip.w;
    let uv = proj.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    // The cascades fade out over their last quarter, as `shadow_factor`'s do
    let fade = 1.0 - smoothstep(far * 0.75, far, view_depth);
    return mix(1.0, light_at_tap(uv, cascade, proj.z), fade);
}

// The casting spot's map
fn light_at_spot_shadow(world_pos: vec3<f32>, light_pos: vec3<f32>, light_dir: vec3<f32>) -> f32 {
    if (shadow.spot.w <= 0.0) {
        return 1.0;
    }
    let near = shadow.spot.x;
    let z_axis = max(dot(world_pos - light_pos, normalize(light_dir)), near);
    let texel_world = 2.0 * z_axis * shadow.spot.z * light_at_texel();
    let toward = normalize(light_pos - world_pos);
    let clip = shadow.spot_view_proj * vec4<f32>(world_pos + toward * texel_world * 2.0, 1.0);
    if (clip.w <= near) {
        return 1.0;
    }
    let proj = clip.xyz / clip.w;
    return light_at_tap(proj.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5), SPOT_SHADOW_LAYER, proj.z);
}

// The casting point light's cube: the face the way from the lamp falls on,
// in its square of the layer
fn light_at_point_shadow(world_pos: vec3<f32>, light_pos: vec3<f32>) -> f32 {
    if (shadow.point.w <= 0.0) {
        return 1.0;
    }
    let near = shadow.point.x;
    let tile = shadow.point_atlas.x;
    let face_texel = 1.0 / max(shadow.point_atlas.y, 1.0);
    let a = abs(world_pos - light_pos);
    let z_axis = max(max(max(a.x, a.y), a.z), near);
    let texel_world = 2.0 * z_axis * shadow.point.z * face_texel;
    let biased = world_pos + normalize(light_pos - world_pos) * texel_world * 2.0;
    let face = point_face(biased - light_pos);
    let clip = shadow.point_view_proj[face] * vec4<f32>(biased, 1.0);
    if (clip.w <= near) {
        return 1.0;
    }
    let proj = clip.xyz / clip.w;
    let face_uv = clamp(proj.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5),
        vec2<f32>(0.5 * face_texel), vec2<f32>(1.0 - 0.5 * face_texel));
    let origin = vec2<f32>(f32(face % 3), f32(face / 3)) * tile;
    return light_at_tap(origin + face_uv * tile, POINT_SHADOW_LAYER, proj.z);
}

// Everything arriving at `world_pos`, `view_depth` from the camera (which
// picks the sun's cascade): linear, the scene's units
fn light_at(world_pos: vec3<f32>, view_depth: f32) -> vec3<f32> {
    var light = 0.5 * (lights.ambient_sky.rgb + lights.ambient_ground.rgb);
    var direct = vec3<f32>(0.0);
    for (var i = 0u; i < min(lights.directional_count, 4u); i = i + 1u) {
        let d = lights.directional_lights[i];
        var lit = 1.0;
        if (i == 0u) {
            lit = light_at_sun_shadow(world_pos, view_depth, normalize(d.direction));
        }
        let radiance = d.color * d.intensity * water_sun(world_pos, normalize(d.direction), lit) * lit;
        direct += radiance;
    }
    for (var i = 0u; i < min(lights.point_count, 16u); i = i + 1u) {
        let p = lights.point_lights[i];
        let distance = length(p.position - world_pos);
        let atten = attenuation(max(distance, p.source_radius), p.radius);
        var radiance = p.color * p.intensity * atten * water_reach(distance);
        if (p.shadow > 0.5 && atten > 0.0) {
            radiance = radiance * light_at_point_shadow(world_pos, p.position);
        }
        direct += radiance;
    }
    for (var i = 0u; i < min(lights.spot_count, 8u); i = i + 1u) {
        let s = lights.spot_lights[i];
        let light_vec = s.position - world_pos;
        let atten = attenuation(max(length(light_vec), s.source_radius), s.radius);
        let cone = spot_cone_factor(-light_vec, s.direction, s.inner_angle, s.outer_angle);
        var radiance = s.color * s.intensity * atten * cone * water_reach(length(light_vec));
        if (s.shadow > 0.5 && atten * cone > 0.0) {
            radiance = radiance * light_at_spot_shadow(world_pos, s.position, s.direction);
        }
        direct += radiance;
    }
    return light + direct / PI;
}
