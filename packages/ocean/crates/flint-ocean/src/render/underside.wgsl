// The water's surface seen from below (#2319): the plane at the scene's
// `[environment] water_surface`, drawn when the eye is under it and the
// scene has no sea of its own to draw.
//
// Light leaving water for air bends away from the normal, and past the
// critical angle (asin(1 / 1.333), about 48.6 degrees) it cannot leave at
// all. So from below the whole sky is squeezed into a cone about 97
// degrees across overhead, Snell's window, and beyond its rim the surface
// is a mirror: total internal reflection shows the water below. Fresnel
// joins the two, the reflection rising to all of it at the rim.
//
// Drawn for a scene with a `water_underside` (the ocean package's). The
// surface's ripples are the caustics' (`water_surface_normal`, the
// same seven bent sines as `water_caustic_net`), so the light moving on the
// floor and the window's wobbling rim move together, on the same clock.
//
// Needs lights.wgsl, light_bindings.wgsl, tonemap.wgsl and
// mesh_vertex.wgsl in front (`underside::source`).

struct UndersideUniforms {
    // The backdrop's gradient (the procedural sky's colours), which is what
    // the eye meets looking down through the open water: the mirror shows it
    sky_zenith: vec4<f32>,
    sky_horizon: vec4<f32>,
    // rgb + haze strength in alpha
    sky_haze: vec4<f32>,
    // x = 1 when the shader tonemaps itself (no HDR chain), y = 1 when the
    // procedural sky draws (else the mirror shows the ambient ground), z =
    // the plane's half-width in metres, w = unused
    params: vec4<f32>,
    // The component's: x = window (the sky's light through it, 1 as it
    // is), y = ripples (1 a light breeze, 0 calm), z, w = unused
    look: vec4<f32>,
};

@group(1) @binding(0)
var<uniform> underside: UndersideUniforms;

struct UndersideOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
};

// A square of the plane round the eye, at the surface's height: two
// triangles from the vertex index, no buffer
@vertex
fn vs_underside(@builtin(vertex_index) index: u32) -> UndersideOut {
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let c = corners[index] * underside.params.z;
    let eye = transform.camera_pos;
    let p = vec3<f32>(eye.x + c.x, lights.water.w, eye.z + c.y);
    var out: UndersideOut;
    out.clip_position = clip_of(vec4<f32>(p, 1.0));
    out.world_pos = p;
    return out;
}

// What comes down through the window from a way `T` into the air: the open
// sky, paler toward its horizon (the window's rim), and the sun's disc and
// glare, all in the light of the sun that lights the water
fn underside_air(T: vec3<f32>) -> vec3<f32> {
    var air = lights.ambient_sky.rgb;
    if (lights.directional_count > 0u) {
        let sun = lights.directional_lights[0];
        let L = normalize(sun.direction);
        let radiance = sun.color * sun.intensity;
        let up = clamp(T.y, 0.0, 1.0);
        let blue = mix(vec3<f32>(0.9, 0.95, 1.0), vec3<f32>(0.42, 0.62, 1.0), pow(up, 0.6));
        air = air + radiance * blue * 0.3;
        let toward = max(dot(T, L), 0.0);
        air = air + radiance * (pow(toward, 1800.0) * 24.0 + pow(toward, 48.0) * 0.6);
    }
    return air * underside.look.x;
}

// What the mirror shows down a way `R` into the water: the backdrop the
// eye would meet looking that way, darker straight down, where no light
// comes from, than off to the side
fn underside_water(R: vec3<f32>) -> vec3<f32> {
    let down = abs(clamp(R.y, -1.0, 1.0));
    var water = lights.ambient_ground.rgb;
    if (underside.params.y > 0.5) {
        // The sky shader's gradient below its horizon is the horizon's
        // colour under its haze
        water = mix(underside.sky_horizon.rgb, underside.sky_haze.rgb,
            exp(-down * 9.0) * underside.sky_haze.a);
    }
    return water * (0.55 + 0.75 * exp(-down * 4.0));
}

@fragment
fn fs_underside(in: UndersideOut) -> @location(0) vec4<f32> {
    let to_surface = in.world_pos - transform.camera_pos;
    let distance = length(to_surface);
    let I = to_surface / max(distance, 1e-4);
    // The surface faces the eye: down
    // As steep as the caustics are strong, a light breeze's few degrees at
    // full strength and ripples 1: no caustics, a calm surface
    let N = water_surface_normal(in.world_pos,
        0.12 * saturate(lights.caustics.x) * underside.look.y);
    let facing = -N;
    let R = reflect(I, facing);
    // Into the air, or nothing past the critical angle. Water bends red a
    // little less than blue, so red escapes a little further out, and the
    // window's rim is fringed: one refraction a colour
    let etas = vec3<f32>(1.331, 1.334, 1.340);
    var escapes = vec3<f32>(0.0);
    var T = vec3<f32>(0.0);
    for (var c = 2; c >= 0; c = c - 1) {
        let t = refract(I, facing, etas[c]);
        if (dot(t, t) > 0.0) {
            // Schlick's on the thinner side: from the angle out in the
            // air, which reaches 90 degrees at the window's rim
            let cos_t = clamp(dot(t, N), 0.0, 1.0);
            let r0 = 0.0204;
            escapes[c] = 1.0 - (r0 + (1.0 - r0) * pow(1.0 - cos_t, 5.0));
            // The sky is looked up along the reddest way that leaves
            T = t;
        }
    }
    var color = underside_water(R) * (vec3<f32>(1.0) - escapes);
    if (any(escapes > vec3<f32>(0.0))) {
        color = color + underside_air(T) * escapes;
    }
    // What the water between the surface and the eye takes on the way
    color = color * water_reach(distance);
    if (underside.params.x > 0.5) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}
