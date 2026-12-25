// Flint terrain shader — splat-map texture blending + PBR lighting
// Uses the same Vertex format as the main PBR shader (position, normal, color, uv)
// Lighting is the scene's shared WGSL (lights.wgsl, light_bindings.wgsl,
// brdf.wgsl, shadows.wgsl, direct_light.wgsl, tonemap.wgsl), put in front of
// this file by `wgsl_sources::TERRAIN` (#738), and the transform group and a
// mesh's vertex products (mesh_vertex.wgsl, #1244), which the style mask
// redraws a chunk with.

struct TerrainUniforms {
    texture_tile: f32,
    metallic: f32,
    roughness: f32,
    enable_tonemapping: u32,
    // The renderer's debug view (`DebugMode::as_u32`, #1692): read by
    // `fs_debug` alone, so the lit path never branches on it.
    debug_mode: u32,
    _pad: u32,
    // Chunks along x and z, so `fs_wire` can find a chunk's border in the
    // terrain-wide UV.
    chunks: vec2<f32>,
    // Each layer's surface past its colour (#1823), read by the layered
    // stages alone: its roughness (its own, else the terrain's) and its
    // LAYER_NORMAL / LAYER_TRIPLANAR bits.
    layer_roughness: vec4<f32>,
    layer_flags: vec4<u32>,
    // Each layer's glitter (#2425): 0 none, 1 a sunlit snow's
    // worth. Read by the layered stages alone, through `snow_glints`.
    layer_sparkle: vec4<f32>,
};

// Bind group 1: Terrain material
@group(1) @binding(0)
var<uniform> terrain: TerrainUniforms;

@group(1) @binding(1)
var splat_texture: texture_2d<f32>;
@group(1) @binding(2)
var splat_sampler: sampler;

@group(1) @binding(3)
var layer0_texture: texture_2d<f32>;
@group(1) @binding(4)
var layer0_sampler: sampler;

@group(1) @binding(5)
var layer1_texture: texture_2d<f32>;
@group(1) @binding(6)
var layer1_sampler: sampler;

@group(1) @binding(7)
var layer2_texture: texture_2d<f32>;
@group(1) @binding(8)
var layer2_sampler: sampler;

@group(1) @binding(9)
var layer3_texture: texture_2d<f32>;
@group(1) @binding(10)
var layer3_sampler: sampler;

// The layers' normal maps (#1823), linear, sharing one repeating sampler.
// Bound for every terrain (a missing one flat); sampled only by the layered
// stages, and only for a layer whose LAYER_NORMAL bit is set.
@group(1) @binding(11)
var layer0_normal: texture_2d<f32>;
@group(1) @binding(12)
var layer1_normal: texture_2d<f32>;
@group(1) @binding(13)
var layer2_normal: texture_2d<f32>;
@group(1) @binding(14)
var layer3_normal: texture_2d<f32>;
@group(1) @binding(15)
var normal_sampler: sampler;

// Bind group 2: Lights + shadows (light_bindings.wgsl)

// Vertex I/O
struct VertexInput {
    @location(0) position: vec3<f32>,
    @location(1) normal: vec3<f32>,
    @location(2) color: vec4<f32>,
    @location(3) uv: vec2<f32>,
};

struct VertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
};

// How much deeper a skirt draws than the ground it hangs from (#1922), in
// the depth buffer's own units: four of its steps (2^-22) wherever the
// depth is past half (anything farther than twice the near plane). A skirt
// meets the ground beside it at one depth, and far off one step is metres
// (1.3 at 1.5 km), so without this the first drawn of the two won the
// pixel, and an upright skirt picks its layers' mips unlike the ground. A
// skirt's vertices are its own, marked by an alpha under a half; the
// ground's alpha is 1, so it adds exactly 0 and its depth is unchanged.
const SKIRT_DEPTH: f32 = 2.384185791015625e-7;

@vertex
fn vs_main(in: VertexInput) -> VertexOutput {
    var out: VertexOutput;
    let world_pos = world_of(vec4<f32>(in.position, 1.0));
    out.clip_position = clip_of(world_pos);
    out.clip_position.z += select(0.0, SKIRT_DEPTH, in.color.a < 0.5) * out.clip_position.w;
    out.normal = world_normal_of(in.normal);
    out.world_pos = world_pos.xyz;
    out.uv = in.uv;
    return out;
}

@fragment
fn fs_main(in: VertexOutput) -> @location(0) vec4<f32> {
    let N = normalize(in.normal);
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);

    // Sample splat map at terrain UV (normalized over entire terrain)
    let splat = textureSample(splat_texture, splat_sampler, in.uv);

    // Compute tiling UV from world position
    let tile_uv = in.world_pos.xz * terrain.texture_tile / 100.0;

    // Sample layer textures
    let c0 = textureSample(layer0_texture, layer0_sampler, tile_uv).rgb;
    let c1 = textureSample(layer1_texture, layer1_sampler, tile_uv).rgb;
    let c2 = textureSample(layer2_texture, layer2_sampler, tile_uv).rgb;
    let c3 = textureSample(layer3_texture, layer3_sampler, tile_uv).rgb;

    // Blend by splat weights (normalize to avoid darkening)
    let total_weight = max(splat.r + splat.g + splat.b + splat.a, 0.001);
    let albedo = (c0 * splat.r + c1 * splat.g + c2 * splat.b + c3 * splat.a) / total_weight;

    let metallic = terrain.metallic;
    let roughness = max(terrain.roughness, 0.04);

    // Compute f0 (base reflectance)
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);

    // View depth for shadow cascade selection
    let view_depth = length(transform.camera_pos - in.world_pos);

    // The scene's lights, through the meshes' own loops (#738): terrain now
    // takes the cascades' normal offset, area sources and the clay levers.
    // No normal map, so the shading normal is the surface's own.
    var color = direct_light(in.world_pos, N, N, V, albedo, f0, metallic, roughness,
        n_dot_v, view_depth, in.clip_position.xy);

    // Hemisphere ambient
    let sky_weight = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient;

    // Tonemapping (only when post-processing is disabled)
    // Output stays LINEAR — the sRGB render target applies gamma encoding.
    if (terrain.enable_tonemapping == 1u) {
        color = aces_filmic(color);
    }

    return vec4<f32>(color, 1.0);
}

// --- Debug views (#1692) ---------------------------------------------------
//
// The renderer's debug views draw a chunk through these two fragment stages
// (`TerrainDebugPipelines`), never through `fs_main`, so `fs_main` stays the
// code it was and a frame with no debug view draws the same bytes. The splat
// blend below is `fs_main`'s, written out again for the same reason.

// The splat map's blend of the four layers at this fragment: `fs_main`'s albedo.
fn splat_albedo(in: VertexOutput) -> vec3<f32> {
    let splat = textureSample(splat_texture, splat_sampler, in.uv);
    let tile_uv = in.world_pos.xz * terrain.texture_tile / 100.0;
    let c0 = textureSample(layer0_texture, layer0_sampler, tile_uv).rgb;
    let c1 = textureSample(layer1_texture, layer1_sampler, tile_uv).rgb;
    let c2 = textureSample(layer2_texture, layer2_sampler, tile_uv).rgb;
    let c3 = textureSample(layer3_texture, layer3_sampler, tile_uv).rgb;
    let total_weight = max(splat.r + splat.g + splat.b + splat.a, 0.001);
    return (c0 * splat.r + c1 * splat.g + c2 * splat.b + c3 * splat.a) / total_weight;
}

// The mesh shader's debug modes (`shade` in pbr_surface.wgsl), for a chunk:
// 1 normals, 2 depth, 3 UV checker, 4 unlit (the splat's albedo), 5
// metallic (red) and roughness (green). Untonemapped, as the meshes' are.
@fragment
fn fs_debug(in: VertexOutput) -> @location(0) vec4<f32> {
    let dm = terrain.debug_mode;
    if (dm == 1u) {
        let N = normalize(in.normal);
        return vec4<f32>(N * 0.5 + 0.5, 1.0);
    }
    if (dm == 2u) {
        let linear = pow(in.clip_position.z, 0.4);
        return vec4<f32>(vec3<f32>(linear), 1.0);
    }
    if (dm == 3u) {
        // The terrain-wide UV (the splat map's), as a mesh's checker reads its own
        let freq = 8.0;
        let cx = floor(in.uv.x * freq);
        let cy = floor(in.uv.y * freq);
        let checker = ((cx + cy) % 2.0 + 2.0) % 2.0;
        let col = mix(vec3<f32>(0.15, 0.15, 0.15), vec3<f32>(0.95, 0.55, 0.95), checker);
        return vec4<f32>(col, 1.0);
    }
    if (dm == 5u) {
        return vec4<f32>(terrain.metallic, max(terrain.roughness, 0.04), 0.0, 1.0);
    }
    return vec4<f32>(splat_albedo(in), 1.0);
}

// A chunk's triangles as lines (the wireframe views): ink for every edge,
// and amber where the edge lies on a chunk's border, so the grid of chunks
// (and which of them the camera culled) reads at a glance. The terrain-wide
// UV is a whole number of chunks along a border, and only meets one at a
// vertex anywhere else.
@fragment
fn fs_wire(in: VertexOutput) -> @location(0) vec4<f32> {
    let g = in.uv * terrain.chunks;
    let off = abs(g - round(g));
    if (min(off.x, off.y) < 1.0e-4) {
        // Opaque: both chunks on a border draw it, and must agree
        return vec4<f32>(1.0, 0.45, 0.08, 1.0);
    }
    return vec4<f32>(0.015, 0.02, 0.03, 0.6);
}

// --- Layered surfaces (#1823) ----------------------------------------------
//
// A terrain whose layers ask for more than a colour (a normal map, a
// roughness of its own, triplanar) draws through `fs_layered` and, in the
// debug views, `fs_debug_layered` (`TerrainFeature` picks them by
// `TerrainRenderer::layered`). Every other terrain draws through `fs_main`
// above, untouched, so its pixels are the ones it always had.
//
// Each layer's texture is sampled at the world position times
// `texture_tile / 100`, as `fs_main` samples it: from above (x, z), or, with
// LAYER_TRIPLANAR, from all three axes blended by the surface's normal, the
// top plane's coordinates the planar ones, so a triplanar layer on flat
// ground draws what a planar one does. On the side planes the image's up is
// the world's up. A normal map is green up (OpenGL's, glTF's): its x leans
// the surface toward +u, its y toward the image's top, and the lean is laid
// on the geometric normal (UDN: the map's x and y added in the plane's own
// axes), weighted by the splat as the colours are, then normalized.

const LAYER_NORMAL: u32 = 1u;
const LAYER_TRIPLANAR: u32 = 2u;

// How much each axis's plane counts at a surface of normal N: sharpened, so
// a slope takes the top plane and a cliff its side plane, with a short
// blend at the turn.
fn triplanar_weights(N: vec3<f32>) -> vec3<f32> {
    let w = pow(abs(N), vec3<f32>(4.0));
    return w / (w.x + w.y + w.z);
}

// A layer's colour at tiled position `p`.
fn layer_color(t: texture_2d<f32>, s: sampler, flags: u32, p: vec3<f32>, w: vec3<f32>) -> vec3<f32> {
    if ((flags & LAYER_TRIPLANAR) != 0u) {
        let x = textureSample(t, s, vec2<f32>(p.z, -p.y)).rgb;
        let y = textureSample(t, s, p.xz).rgb;
        let z = textureSample(t, s, vec2<f32>(p.x, -p.y)).rgb;
        return x * w.x + y * w.y + z * w.z;
    }
    return textureSample(t, s, p.xz).rgb;
}

// The map's lean at `uv`, in the plane whose u runs along `T` and v along
// `B` (world directions): green up is toward -v, the image's top.
fn map_lean(t: texture_2d<f32>, uv: vec2<f32>, T: vec3<f32>, B: vec3<f32>) -> vec3<f32> {
    let m = textureSample(t, normal_sampler, uv).xy * 2.0 - 1.0;
    return m.x * T - m.y * B;
}

// A layer's lean of the geometric normal, zero without a normal map.
fn layer_lean(t: texture_2d<f32>, flags: u32, p: vec3<f32>, w: vec3<f32>) -> vec3<f32> {
    if ((flags & LAYER_NORMAL) == 0u) {
        return vec3<f32>(0.0);
    }
    let X = vec3<f32>(1.0, 0.0, 0.0);
    let Y = vec3<f32>(0.0, 1.0, 0.0);
    let Z = vec3<f32>(0.0, 0.0, 1.0);
    // The top plane: u along +x, v along +z
    let top = map_lean(t, p.xz, X, Z);
    if ((flags & LAYER_TRIPLANAR) != 0u) {
        // The side planes: u along +z or +x, v down the world's y
        let side_x = map_lean(t, vec2<f32>(p.z, -p.y), Z, -Y);
        let side_z = map_lean(t, vec2<f32>(p.x, -p.y), X, -Y);
        return side_x * w.x + top * w.y + side_z * w.z;
    }
    return top;
}

// What a layered terrain is at a fragment: the splat's blend of the layers'
// colours, normals and roughness.
struct LayeredSurface {
    albedo: vec3<f32>,
    normal: vec3<f32>,
    roughness: f32,
    sparkle: f32,
};

fn layered_surface(in: VertexOutput, N: vec3<f32>) -> LayeredSurface {
    let splat = textureSample(splat_texture, splat_sampler, in.uv);
    let total = max(splat.r + splat.g + splat.b + splat.a, 0.001);
    let p = in.world_pos * terrain.texture_tile / 100.0;
    let w = triplanar_weights(N);
    let f = terrain.layer_flags;

    let c0 = layer_color(layer0_texture, layer0_sampler, f.x, p, w);
    let c1 = layer_color(layer1_texture, layer1_sampler, f.y, p, w);
    let c2 = layer_color(layer2_texture, layer2_sampler, f.z, p, w);
    let c3 = layer_color(layer3_texture, layer3_sampler, f.w, p, w);

    let lean = layer_lean(layer0_normal, f.x, p, w) * splat.r
        + layer_lean(layer1_normal, f.y, p, w) * splat.g
        + layer_lean(layer2_normal, f.z, p, w) * splat.b
        + layer_lean(layer3_normal, f.w, p, w) * splat.a;

    var out: LayeredSurface;
    out.albedo = (c0 * splat.r + c1 * splat.g + c2 * splat.b + c3 * splat.a) / total;
    out.normal = normalize(N + lean / total);
    out.roughness = max(dot(splat, terrain.layer_roughness) / total, 0.04);
    out.sparkle = dot(splat, terrain.layer_sparkle) / total;
    return out;
}

// --- Glitter (#2425) -----------------------------------------------
//
// Sunlit snow glitters: each crystal is a tiny mirror turned its own way,
// and the few that face halfway between the sun and the eye flash. The
// crystals lie on a lattice over the world, one a cell, each a facet tilted
// at random off the surface's normal; one within a few degrees of the half
// vector flashes with the sun's light (a layer's `sparkle` widens that
// cone, so more of them flash: 0 none), in the
// sun's shadow as the snow is. The lattice grows with the pixel's size on
// the ground (two sizes blended), so a flash stays about a pixel across
// however far off it is, and the flashes fade out by GLINT_FAR. Each flash
// is brighter than the snow round it by GLINT_GAIN, so bloom takes it. A
// terrain whose layers set no sparkle reads no lattice and draws as before.

// The lattice's cell up close, in metres: a crystal a couple of centimetres
// apart, a few pixels across at a skier's feet
const GLINT_CELL: f32 = 0.02;
// Metres past which no flash is drawn (they thin from a third of it)
const GLINT_FAR: f32 = 240.0;
// A flash's light over the sun's own on the snow
const GLINT_GAIN: f32 = 7.0;
// The mirror cone at a sparkle of 1, as 1 less its cosine: about 9 degrees,
// so about one crystal in a hundred flashes when the sun and the eye are
// where facets can face between them. A layer's sparkle scales it, so
// sparkle says how many crystals flash, not how bright each is
const GLINT_CONE: f32 = 0.012;

// Three hashes in [0, 1) of a cell, the lattice level salting it
fn glint_hash(c: vec3<i32>, salt: u32) -> vec3<f32> {
    var v = bitcast<vec3<u32>>(c) * 1664525u + vec3<u32>(1013904223u + salt, 2654435769u, 97u * salt + 7u);
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    v = v ^ (v >> vec3<u32>(16u));
    v.x += v.y * v.z;
    v.y += v.z * v.x;
    v.z += v.x * v.y;
    return vec3<f32>(v >> vec3<u32>(8u)) * (1.0 / 16777216.0);
}

// The flash of the crystal in the cell holding `p` on a lattice of `cell`
// metres: its facet `N` tilted by up to about 45 degrees, flashing as it
// comes within the mirror cone of `H` whose cosine is `1 - cone`, whole in
// its inner half. The cone's solid angle is in proportion to `cone`, so
// the share of crystals that flash is too
fn glint_at(p: vec3<f32>, cell: f32, level: u32, N: vec3<f32>, H: vec3<f32>, cone: f32) -> f32 {
    let r = glint_hash(vec3<i32>(floor(p / cell)), level);
    let facet = normalize(N + (r * 2.0 - 1.0) * 0.8);
    return smoothstep(1.0 - cone, 1.0 - 0.5 * cone, dot(facet, H));
}

// The glitter's light at a fragment of `sparkle` (the layers' blend), its
// shading normal `N` and geometric `geo`, seen from `V` and `view_depth`
// away, the pixel `footprint` metres on the ground (taken where control
// flow was uniform). The sun is the first directional light.
fn snow_glints(world_pos: vec3<f32>, geo: vec3<f32>, N: vec3<f32>, V: vec3<f32>,
    view_depth: f32, footprint: f32, sparkle: f32) -> vec3<f32> {
    if (sparkle <= 0.0 || lights.directional_count == 0u || view_depth > GLINT_FAR) {
        return vec3<f32>(0.0);
    }
    let sun = lights.directional_lights[0];
    let L = normalize(sun.direction);
    let n_dot_l = dot(N, L);
    if (n_dot_l <= 0.0 || dot(geo, L) <= 0.0) {
        return vec3<f32>(0.0);
    }
    let H = normalize(L + V);
    let lod = max(log2(max(footprint * 1.5, 1.0e-6) / GLINT_CELL), 0.0);
    let l0 = floor(lod);
    let cell = GLINT_CELL * exp2(l0);
    let cone = GLINT_CONE * min(sparkle, 4.0);
    let near = glint_at(world_pos, cell, u32(l0), N, H, cone);
    let far = glint_at(world_pos, cell * 2.0, u32(l0) + 1u, N, H, cone);
    let g = mix(near, far, lod - l0);
    if (g <= 0.0) {
        return vec3<f32>(0.0);
    }
    let fade = 1.0 - smoothstep(GLINT_FAR / 3.0, GLINT_FAR, view_depth);
    let lit = shadow_factor(world_pos, view_depth, geo);
    return sun.color * sun.intensity * (GLINT_GAIN * g * fade * lit * sqrt(n_dot_l));
}

// The pixel's size on the ground: the geometric mean of its two sides,
// so a grazing view isn't blurred by its long side
fn glint_footprint(world_pos: vec3<f32>) -> f32 {
    let dx = dpdx(world_pos.xz);
    let dy = dpdy(world_pos.xz);
    return sqrt(length(dx) * length(dy));
}

@fragment
fn fs_layered(in: VertexOutput) -> @location(0) vec4<f32> {
    let footprint = glint_footprint(in.world_pos);
    let geo = normalize(in.normal);
    let surface = layered_surface(in, geo);
    let N = surface.normal;
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);
    let albedo = surface.albedo;
    let metallic = terrain.metallic;
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let view_depth = length(transform.camera_pos - in.world_pos);

    // The geometric normal for the shadows' offset, the mapped one to shade
    var color = direct_light(in.world_pos, geo, N, V, albedo, f0, metallic, surface.roughness,
        n_dot_v, view_depth, in.clip_position.xy);
    color += snow_glints(in.world_pos, geo, N, V, view_depth, footprint, surface.sparkle);

    let sky_weight = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient;

    if (terrain.enable_tonemapping == 1u) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}

// `fs_debug` for a layered terrain: the normals view shows the mapped
// normal, metal/rough the layers' roughness, unlit the layered colour.
@fragment
fn fs_debug_layered(in: VertexOutput) -> @location(0) vec4<f32> {
    let dm = terrain.debug_mode;
    let surface = layered_surface(in, normalize(in.normal));
    if (dm == 1u) {
        return vec4<f32>(surface.normal * 0.5 + 0.5, 1.0);
    }
    if (dm == 2u) {
        let linear = pow(in.clip_position.z, 0.4);
        return vec4<f32>(vec3<f32>(linear), 1.0);
    }
    if (dm == 3u) {
        let freq = 8.0;
        let cx = floor(in.uv.x * freq);
        let cy = floor(in.uv.y * freq);
        let checker = ((cx + cy) % 2.0 + 2.0) % 2.0;
        let col = mix(vec3<f32>(0.15, 0.15, 0.15), vec3<f32>(0.95, 0.55, 0.95), checker);
        return vec4<f32>(col, 1.0);
    }
    if (dm == 5u) {
        return vec4<f32>(terrain.metallic, surface.roughness, 0.0, 1.0);
    }
    return vec4<f32>(surface.albedo, 1.0);
}
