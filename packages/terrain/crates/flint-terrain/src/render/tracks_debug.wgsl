// --- Tracks in the debug views (#2273) --------------------------------------
//
// `fs_debug` and `fs_debug_layered` for a terrain with tracks over it, in a
// module of their own: `tracked_source()` then this file, so the tracked lit
// module (`fs_tracked`) is the bytes #1987 made, and a terrain with no track
// draws its debug views through the plain module as it always did.
//
// Each view shows what the lit stage shades with: the normals view the
// groove's leaned normal, unlit the pressed snow's colour, metal/rough the
// churned snow's roughness. Depth and the UV checker are the surface's, as
// the groove is no geometry.
//
// Both take `vs_tracked`'s output, as the lit twins do (#2274): a pixel that
// reads no track shades what `fs_debug` / `fs_debug_layered` shade.

// The UV checker both debug stages draw (mode 3), on the terrain-wide UV.
fn track_debug_checker(uv: vec2<f32>) -> vec4<f32> {
    let freq = 8.0;
    let cx = floor(uv.x * freq);
    let cy = floor(uv.y * freq);
    let checker = ((cx + cy) % 2.0 + 2.0) % 2.0;
    let col = mix(vec3<f32>(0.15, 0.15, 0.15), vec3<f32>(0.95, 0.55, 0.95), checker);
    return vec4<f32>(col, 1.0);
}

@fragment
fn fs_debug_tracked(tracked: TrackedVertexOutput) -> @location(0) vec4<f32> {
    let in = track_plain_input(tracked);
    // Taken first, where control flow is uniform
    let footprint = track_footprint(in.world_pos);
    let dm = terrain.debug_mode;
    let geo = normalize(in.normal);
    let t = track_sample(in.world_pos.xz, footprint, tracked.track_near);
    if (dm == 1u) {
        var N = geo;
        if (t.read) {
            N = track_normal(geo, t);
        }
        return vec4<f32>(N * 0.5 + 0.5, 1.0);
    }
    if (dm == 2u) {
        let linear = pow(in.clip_position.z, 0.4);
        return vec4<f32>(vec3<f32>(linear), 1.0);
    }
    if (dm == 3u) {
        return track_debug_checker(in.uv);
    }
    if (dm == 5u) {
        var roughness = max(terrain.roughness, 0.04);
        if (t.read) {
            roughness = track_roughness(roughness, t);
        }
        return vec4<f32>(terrain.metallic, roughness, 0.0, 1.0);
    }
    var albedo = splat_albedo(in);
    if (t.read) {
        albedo = track_albedo(albedo, t);
    }
    return vec4<f32>(albedo, 1.0);
}

@fragment
fn fs_debug_layered_tracked(tracked: TrackedVertexOutput) -> @location(0) vec4<f32> {
    let in = track_plain_input(tracked);
    let footprint = track_footprint(in.world_pos);
    let dm = terrain.debug_mode;
    let geo = normalize(in.normal);
    let surface = layered_surface(in, geo);
    let t = track_sample(in.world_pos.xz, footprint, tracked.track_near);
    if (dm == 1u) {
        var N = surface.normal;
        if (t.read) {
            // As `fs_layered_tracked`: pressed snow has lost its ripples
            let settled = normalize(mix(surface.normal, geo, clamp(t.depth / 0.02, 0.0, 1.0) * 0.85));
            N = track_normal(settled, t);
        }
        return vec4<f32>(N * 0.5 + 0.5, 1.0);
    }
    if (dm == 2u) {
        let linear = pow(in.clip_position.z, 0.4);
        return vec4<f32>(vec3<f32>(linear), 1.0);
    }
    if (dm == 3u) {
        return track_debug_checker(in.uv);
    }
    if (dm == 5u) {
        var roughness = surface.roughness;
        if (t.read) {
            roughness = track_roughness(roughness, t);
        }
        return vec4<f32>(terrain.metallic, roughness, 0.0, 1.0);
    }
    var albedo = surface.albedo;
    if (t.read) {
        albedo = track_albedo(albedo, t);
    }
    return vec4<f32>(albedo, 1.0);
}
