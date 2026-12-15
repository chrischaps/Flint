// Volumetric lighting (god rays) ray-march shader
//
// Renders at half resolution. For each pixel, reconstructs world position from
// depth, then ray-marches from camera toward the pixel, gathering at each step
// the light the medium there throws toward the eye: the suns' through their
// cascades (shafts), a spot's inside its cone (a beam) and a point light's
// inside its reach (a glow), each through its shadow map where it casts
// (#2312). Under a scene's water (`lights.water`, #2313) each light is what
// the water left of it, on its way to the sample and from there to the eye,
// the first sun's shafts carry the surface's caustics, and over the water's
// surface the air is clear.

struct VolumetricUniforms {
    inv_view_proj: mat4x4<f32>,
    camera_pos: vec3<f32>,
    num_samples: f32,
    density: f32,
    max_distance: f32,
    decay: f32,
    near: f32,
    far: f32,
    // Henyey-Greenstein g: how far forward the medium throws light
    anisotropy: f32,
    // 1 when the sun's cascades were drawn this frame: without them a sun
    // would light the air inside every wall, so it lights none
    sun_shadowed: f32,
    // What a metre of the medium takes from a sample's light on its way to
    // the eye, on top of `decay`
    extinction: f32,
};

@group(0) @binding(0)
var<uniform> params: VolumetricUniforms;

// Group 1: Depth texture + nearest sampler
@group(1) @binding(0)
var depth_texture: texture_2d<f32>;
@group(1) @binding(1)
var depth_sampler_nn: sampler;

// Group 2: the scene's light group (lights.wgsl, light_bindings.wgsl, #738):
// the lights, the shadow maps with their comparison sampler, ShadowUniforms

struct VsOut {
    @builtin(position) position: vec4<f32>,
    @location(0) uv: vec2<f32>,
};

@vertex
fn vs_volumetric(@builtin(vertex_index) vid: u32) -> VsOut {
    let x = f32(i32(vid & 1u) * 4 - 1);
    let y = f32(i32(vid >> 1u) * 4 - 1);
    var out: VsOut;
    out.position = vec4<f32>(x, y, 0.0, 1.0);
    out.uv = vec2<f32>(x * 0.5 + 0.5, 1.0 - (y * 0.5 + 0.5));
    return out;
}

// Reconstruct world position from depth buffer
fn world_pos_from_depth(uv: vec2<f32>, depth: f32) -> vec3<f32> {
    let clip = vec4<f32>(uv * 2.0 - 1.0, depth, 1.0);
    let clip_y_flip = vec4<f32>(clip.x, -clip.y, clip.z, 1.0);
    let world = params.inv_view_proj * clip_y_flip;
    return world.xyz / world.w;
}

// Interleaved gradient noise (Jimenez 2014) for the ray's start: a value in
// [0, 1) a pixel whose neighbours differ as much as they can without a
// period a 4x4 Bayer matrix shows. Bayer's fixed cross-hatch read through
// the blur as a fine grid in a dark scene near a strong lamp (#2312); this
// reads as grain, which the bilateral blur takes.
fn jitter_noise(pos: vec2<f32>) -> f32 {
    return fract(52.9829189 * fract(dot(floor(pos), vec2<f32>(0.06711056, 0.00583715))));
}

// Henyey-Greenstein phase function for anisotropic scattering.
// g > 0 = forward scattering (toward light), g = 0 = isotropic, g < 0 = back scattering.
fn henyey_greenstein(cos_theta: f32, g: f32) -> f32 {
    let g2 = g * g;
    let denom = 1.0 + g2 - 2.0 * g * cos_theta;
    return (1.0 - g2) / (4.0 * 3.14159265 * denom * sqrt(denom));
}

// Sample shadow map at a world position (single tap, no PCF)
fn shadow_at(world_pos: vec3<f32>, view_depth: f32) -> f32 {
    let shadow_far = shadow.cascade_splits.z;
    if (view_depth > shadow_far) {
        return 1.0;
    }

    var cascade: i32 = 0;
    if (view_depth > shadow.cascade_splits.x) {
        cascade = 1;
    }
    if (view_depth > shadow.cascade_splits.y) {
        cascade = 2;
    }

    let light_space = shadow.cascade_view_proj[cascade] * vec4<f32>(world_pos, 1.0);
    let proj = light_space.xyz / light_space.w;
    let shadow_uv = vec2<f32>(proj.x * 0.5 + 0.5, 0.5 - proj.y * 0.5);

    if (shadow_uv.x < 0.0 || shadow_uv.x > 1.0 || shadow_uv.y < 0.0 || shadow_uv.y > 1.0) {
        return 1.0;
    }

    let depth = proj.z - 0.002;
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, shadow_uv, cascade, depth);
}


// The casting spot's map at a world position (single tap): 1 = lit
fn spot_shadow_at(world_pos: vec3<f32>) -> f32 {
    if (shadow.spot.w <= 0.0) {
        return 1.0;
    }
    let clip = shadow.spot_view_proj * vec4<f32>(world_pos, 1.0);
    if (clip.w <= shadow.spot.x) {
        return 1.0;
    }
    let proj = clip.xyz / clip.w;
    let uv = proj.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5);
    if (uv.x < 0.0 || uv.x > 1.0 || uv.y < 0.0 || uv.y > 1.0 || proj.z >= 1.0) {
        return 1.0;
    }
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, SPOT_SHADOW_LAYER, proj.z - 0.0005);
}

// The casting point light's cube at a world position (single tap): 1 = lit.
// The faces are tiles of layer 4, three across and two down, in the order
// +X, -X, +Y, -Y, +Z, -Z, picked by `point_face` (shadows.wgsl)
fn point_shadow_at(world_pos: vec3<f32>, light_pos: vec3<f32>) -> f32 {
    if (shadow.point.w <= 0.0) {
        return 1.0;
    }
    let face = point_face(world_pos - light_pos);
    let clip = shadow.point_view_proj[face] * vec4<f32>(world_pos, 1.0);
    if (clip.w <= shadow.point.x) {
        return 1.0;
    }
    let proj = clip.xyz / clip.w;
    if (proj.z >= 1.0) {
        return 1.0;
    }
    let tile = shadow.point_atlas.x;
    let face_uv = clamp(proj.xy * vec2<f32>(0.5, -0.5) + vec2<f32>(0.5), vec2<f32>(0.0), vec2<f32>(1.0));
    let uv = (vec2<f32>(f32(face % 3), f32(face / 3)) + face_uv) * tile;
    return textureSampleCompareLevel(shadow_maps, shadow_sampler, uv, POINT_SHADOW_LAYER, proj.z - 0.0005);
}

// A local light's falloff for the medium: the surfaces' window (it ends at
// `radius`) over an inverse square held within a metre of the lamp, where a
// march's few samples would otherwise find a spike
fn medium_falloff(distance: f32, radius: f32) -> f32 {
    let ratio = distance / max(radius, 0.0001);
    let r2 = ratio * ratio;
    let window = saturate(1.0 - r2 * r2);
    return window * window / (distance * distance + 1.0);
}

// Compute view-space depth from world position
fn view_depth_from_world(world_pos: vec3<f32>) -> f32 {
    return length(world_pos - params.camera_pos);
}

@fragment
fn fs_volumetric(in: VsOut) -> @location(0) vec4<f32> {
    let uv = in.uv;

    // Sample depth
    let depth = textureSample(depth_texture, depth_sampler_nn, uv).r;

    // Sky never writes depth, so only the clear value (1.0) is sky.
    let is_sky = depth >= 1.0;
    var march_dist: f32;
    var ray_norm: vec3<f32>;

    if (is_sky) {
        // For sky pixels, march max_distance along the view ray
        let clip = vec4<f32>(uv * 2.0 - 1.0, 0.5, 1.0);
        let clip_y_flip = vec4<f32>(clip.x, -clip.y, clip.z, 1.0);
        let world = params.inv_view_proj * clip_y_flip;
        let far_pos = world.xyz / world.w;
        ray_norm = normalize(far_pos - params.camera_pos);
        march_dist = params.max_distance;
    } else {
        let world_pos = world_pos_from_depth(uv, depth);
        let ray_dir = world_pos - params.camera_pos;
        let ray_len = length(ray_dir);
        ray_norm = ray_dir / max(ray_len, 0.0001);
        march_dist = min(ray_len, params.max_distance);
    }

    let num_steps = u32(params.num_samples);
    let step_size = march_dist / f32(num_steps);

    // Jitter the ray's start to trade banding for grain the blur takes
    let jitter = jitter_noise(in.position.xy) * step_size;

    var accumulated = vec3<f32>(0.0, 0.0, 0.0);
    var transmittance = 1.0;

    let dir_count = select(0u, min(lights.directional_count, 4u), params.sun_shadowed > 0.5);
    let point_count = min(lights.point_count, 16u);
    let spot_count = min(lights.spot_count, 8u);
    let g = params.anisotropy;
    // What a metre of the medium scatters: 0.01 so user-facing densities
    // near 1.0 give subtle beams
    let scatter = params.density * 0.01;
    // A scene with no water: none, and the march is what it was before it,
    // expression for expression
    let under_water = lights.water_flags.x > 0.5;
    let wet = under_water || any(lights.water.rgb > vec3<f32>(0.0));

    for (var i = 0u; i < num_steps; i = i + 1u) {
        let t = (f32(i) + 0.5) * step_size + jitter;
        let sample_pos = params.camera_pos + ray_norm * t;
        let sample_view_depth = t;

        // Early exit when transmittance is negligible
        if (transmittance < 0.01) {
            break;
        }

        // Over the water's surface the air beside it is clear: only the
        // water is lit
        if (under_water && sample_pos.y > lights.water.w) {
            transmittance = transmittance * params.decay;
            continue;
        }

        var lit = vec3<f32>(0.0);

        // Each volumetric directional light, through the cascades
        if (dir_count > 0u) {
            let shadow_vis = shadow_at(sample_pos, sample_view_depth);
            for (var li = 0u; li < dir_count; li = li + 1u) {
                let light = lights.directional_lights[li];
                if (light.volumetric_intensity > 0.0) {
                    // Henyey-Greenstein forward scattering: bright shafts
                    // when looking toward the light, dim when looking away.
                    // light.direction points toward the light; ray_norm
                    // points from camera into the scene. cos_theta > 0 =
                    // facing light.
                    let phase = henyey_greenstein(dot(ray_norm, normalize(light.direction)), g);
                    var sun = light.volumetric_color;
                    if (wet) {
                        // Down from the surface to the sample, with each
                        // sun's caustics, faded where the cascades shade it
                        sun = sun * water_sun(sample_pos, normalize(light.direction), shadow_vis);
                    }
                    lit = lit + sun * (shadow_vis * light.volumetric_intensity * phase);
                }
            }
        }

        // Each volumetric spot: a beam inside its cone
        for (var li = 0u; li < spot_count; li = li + 1u) {
            let light = lights.spot_lights[li];
            if (light.volumetric <= 0.0) {
                continue;
            }
            let from_lamp = sample_pos - light.position;
            let distance = length(from_lamp);
            if (distance >= light.radius) {
                continue;
            }
            let way = from_lamp / max(distance, 0.0001);
            let cone = spot_cone_factor(way, light.direction, light.inner_angle, light.outer_angle);
            if (cone <= 0.0) {
                continue;
            }
            var vis = 1.0;
            if (light.shadow > 0.5) {
                vis = spot_shadow_at(sample_pos);
            }
            let phase = henyey_greenstein(dot(ray_norm, -way), g);
            var lamp = light.color;
            if (wet) {
                lamp = lamp * water_reach(distance);
            }
            lit = lit + lamp
                * (light.intensity * light.volumetric * medium_falloff(distance, light.radius)
                    * cone * vis * phase);
        }

        // Each volumetric point light: a glow inside its reach
        for (var li = 0u; li < point_count; li = li + 1u) {
            let light = lights.point_lights[li];
            if (light.volumetric <= 0.0) {
                continue;
            }
            let from_lamp = sample_pos - light.position;
            let distance = length(from_lamp);
            if (distance >= light.radius) {
                continue;
            }
            var vis = 1.0;
            if (light.shadow > 0.5) {
                vis = point_shadow_at(sample_pos, light.position);
            }
            let phase = henyey_greenstein(dot(ray_norm, -from_lamp / max(distance, 0.0001)), g);
            var lamp = light.color;
            if (wet) {
                lamp = lamp * water_reach(distance);
            }
            lit = lit + lamp
                * (light.intensity * light.volumetric * medium_falloff(distance, light.radius)
                    * vis * phase);
        }

        // What the medium between the sample and the eye leaves of it
        let home = exp(-params.extinction * t);
        if (wet) {
            // And from the sample to the eye
            lit = lit * water_reach(t);
        }
        accumulated = accumulated + lit * (home * scatter * step_size * transmittance);

        transmittance = transmittance * params.decay;
    }

    return vec4<f32>(accumulated, 1.0);
}
