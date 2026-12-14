// The cave's rock (flint-cave's render feature). Assembled after the core's
// prelude: lights.wgsl, light_bindings.wgsl, brdf.wgsl, shadows.wgsl,
// direct_light.wgsl, tonemap.wgsl and mesh_vertex.wgsl.
//
// A cave's wall has no UVs and wants none: everything here is worked out
// from where a fragment is in the world. The rock's beds, its mottling and
// its grain are noise at that point, so they run unbroken round every
// corner and across every chunk. A vertex brings two numbers the bake
// measured from the field: how open the space before the wall is, and how
// much of a formation the wall is there.

struct CaveUniforms {
    // rgb the rock, a its roughness
    rock: vec4<f32>,
    // rgb its darker beds, a how deep the grain bites
    bed: vec4<f32>,
    // rgb formations
    formation: vec4<f32>,
    // rgb silt
    silt: vec4<f32>,
    // x: 1 when the shader tonemaps (no post-processing)
    frame: vec4<f32>,
};

@group(1) @binding(0)
var<uniform> cave: CaveUniforms;

struct CaveIn {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // r how open, g how much a formation
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

struct CaveOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) shade: vec2<f32>,
};

@vertex
fn vs_cave(in: CaveIn) -> CaveOut {
    var out: CaveOut;
    let world_pos = world_of(vec4<f32>(in.position, 1.0));
    out.clip_position = clip_of(world_pos);
    out.world_pos = world_pos.xyz;
    out.normal = world_normal_of(in.normal);
    out.shade = in.color.rg;
    return out;
}

// A lattice point's value in [0, 1): an integer hash, the same on every GPU
fn cave_lattice(c: vec3<i32>) -> f32 {
    var h = bitcast<u32>(c.x) * 0x9E3779B1u ^ bitcast<u32>(c.y) * 0x85EBCA77u
        ^ bitcast<u32>(c.z) * 0xC2B2AE3Du;
    h = h ^ (h >> 15u);
    h = h * 0x2C1B3C6Du;
    h = h ^ (h >> 12u);
    h = h * 0x297A2D39u;
    h = h ^ (h >> 15u);
    return f32(h >> 8u) * (1.0 / 16777216.0);
}

// Smooth value noise in [0, 1], one wave a unit
fn cave_noise(p: vec3<f32>) -> f32 {
    let f = floor(p);
    let c = vec3<i32>(f);
    let t = p - f;
    let u = t * t * (3.0 - 2.0 * t);
    let x00 = mix(cave_lattice(c), cave_lattice(c + vec3<i32>(1, 0, 0)), u.x);
    let x10 = mix(cave_lattice(c + vec3<i32>(0, 1, 0)), cave_lattice(c + vec3<i32>(1, 1, 0)), u.x);
    let x01 = mix(cave_lattice(c + vec3<i32>(0, 0, 1)), cave_lattice(c + vec3<i32>(1, 0, 1)), u.x);
    let x11 = mix(cave_lattice(c + vec3<i32>(0, 1, 1)), cave_lattice(c + vec3<i32>(1, 1, 1)), u.x);
    return mix(mix(x00, x10, u.y), mix(x01, x11, u.y), u.z);
}

// The rock's grain as a height in [0, 1]: three sizes of pit and ridge,
// the beds' own grain running flatter than it is tall
fn cave_grain(p: vec3<f32>) -> f32 {
    let bedded = vec3<f32>(p.x, p.y * 2.6, p.z);
    var h = cave_noise(bedded * 2.3) * 0.5;
    h += cave_noise(p * 6.1 + vec3<f32>(17.0, 3.0, 9.0)) * 0.3;
    h += cave_noise(p * 15.7 + vec3<f32>(5.0, 41.0, 23.0)) * 0.2;
    return h;
}

@fragment
fn fs_cave(in: CaveOut) -> @location(0) vec4<f32> {
    let p = in.world_pos;
    let geo = normalize(in.normal);
    let to_eye = transform.camera_pos - p;
    let view_depth = length(to_eye);
    let V = to_eye / max(view_depth, 0.0001);
    let open = clamp(in.shade.x, 0.0, 1.0);
    let formation = clamp(in.shade.y, 0.0, 1.0);

    // What faces up gathers silt: smoother, paler, and no beds show
    let silt = smoothstep(0.55, 0.9, geo.y) * (1.0 - formation);

    // The grain tilts the lit normal: its slope across the wall, taken
    // from three more reads a small step away. It fades with distance,
    // where a pixel is wider than a pit
    let near = 1.0 - smoothstep(9.0, 30.0, view_depth);
    var N = geo;
    let bite = cave.bed.a * near * mix(1.0, 0.35, silt) * mix(1.0, 0.5, formation);
    if (bite > 0.001) {
        let e = 0.02;
        let h0 = cave_grain(p);
        let slope = vec3<f32>(
            cave_grain(p + vec3<f32>(e, 0.0, 0.0)) - h0,
            cave_grain(p + vec3<f32>(0.0, e, 0.0)) - h0,
            cave_grain(p + vec3<f32>(0.0, 0.0, e)) - h0,
        ) / e;
        let across = slope - geo * dot(slope, geo);
        N = normalize(geo - across * bite * 0.16);
    }

    // The rock's colour: beds a little off the level, then mottling
    let drift = cave_noise(p * 0.11) * 2.4 + cave_noise(p * 0.37) * 0.6;
    let band = 0.5 + 0.5 * sin((p.y + drift) * 2.9);
    let thin = 0.5 + 0.5 * sin((p.y + drift * 0.6) * 11.3);
    var albedo = mix(cave.rock.rgb, cave.bed.rgb, band * band * 0.75 + thin * 0.12);
    let mottle = cave_noise(p * 0.9 + vec3<f32>(31.0, 7.0, 13.0));
    albedo = albedo * (0.72 + 0.56 * mottle);
    // Flowstone: paler, with streaks that run down it
    let streak = cave_noise(vec3<f32>(p.x * 5.0, p.y * 0.6, p.z * 5.0));
    albedo = mix(albedo, cave.formation.rgb * (0.8 + 0.4 * streak), formation);
    albedo = mix(albedo, cave.silt.rgb * (0.85 + 0.3 * mottle), silt);
    // Crevices hold the dark
    albedo = albedo * mix(0.5, 1.0, open);

    let roughness = clamp(mix(cave.rock.a, cave.rock.a * 0.78, formation), 0.05, 1.0);
    let metallic = 0.0;
    let f0 = vec3<f32>(0.04);
    let n_dot_v = max(dot(N, V), 0.0);

    var color = direct_light(p, geo, N, V, albedo, f0, metallic, roughness,
        n_dot_v, view_depth, in.clip_position.xy);

    // The hemisphere's ambient, less of it the more closed in the wall is
    let sky_weight = N.y * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient * open * open;

    // Tonemapped here only when no post-processing will. The colour stays
    // linear: the target encodes it.
    if (cave.frame.x > 0.5) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}
