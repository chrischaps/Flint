// --- Tracks in the snow (#1987) -------------------------------------------
//
// A terrain with tracks over it draws through `fs_tracked` (or
// `fs_layered_tracked`), a module of its own: `source()` then this file. A
// terrain with none draws through `fs_main` and `fs_layered` as it always
// did, from the module it always had, so no frame without a track moves a
// byte.
//
// The tracks are flint-geometry's `TrackField`, cut into pages of `page`
// texels on one lattice over the world: an atlas of every page over a drawn
// terrain (each with its mips, 64 texels down to 1), and the terrain's page
// table, a texel a page over its footprint holding the page's atlas slot
// plus one (0: no tracks there). A texel is red the depth (a share of
// `depth` metres), green the disturbance, blue and alpha the depth's slope
// along x and z (GRADIENT_MAX metres a metre at 0 and 1, none at 128/255).
//
// The fragment reads them trilinearly: the two mip levels round the pixel's
// footprint, each bilinear by `textureLoad` through the page table (pages
// sit anywhere in the atlas, so the hardware's filter would reach into a
// neighbour slot). A pixel no page reaches reads one table texel and stops
// (two or three near a page's edge); one that a page reaches reads the
// table once a level, but where its four texels straddle two pages.
// The groove is laid over the surface after the layer blend: the depth's
// slope leans the final normal, the depth darkens the snow a little, and
// churned snow is rougher, so it sparkles less.

struct TrackUniforms {
    // The page table's first page (its texel 0, 0), in lattice pages
    first_page: vec2<i32>,
    // Texels along a page's side at level 0
    page: u32,
    // Pages along the atlas's width
    cols: u32,
    // Metres a texel at level 0
    texel: f32,
    // Metres of depth red holds at 1
    depth: f32,
    // The pages' mip levels
    levels: u32,
    // The slope blue and alpha hold at 0 and 1, metres a metre
    gradient_max: f32,
};

@group(3) @binding(0)
var<uniform> tracks: TrackUniforms;
@group(3) @binding(1)
var track_table: texture_2d<u32>;
@group(3) @binding(2)
var track_atlas: texture_2d<f32>;

// What a texel nothing has stamped reads: no depth, level.
const TRACK_EMPTY: vec4<f32> = vec4<f32>(0.0, 0.0, 128.0 / 255.0, 128.0 / 255.0);

// The atlas slot of lattice page `p` plus one; 0 where no page is.
fn track_slot(p: vec2<i32>) -> u32 {
    let cell = p - tracks.first_page;
    let dims = vec2<i32>(textureDimensions(track_table));
    if (any(cell < vec2<i32>(0)) || any(cell >= dims)) {
        return 0u;
    }
    return textureLoad(track_table, cell, 0).r;
}

// Texel `i` of level `l` (that level's lattice of texels).
fn track_texel(i: vec2<i32>, l: u32) -> vec4<f32> {
    let size = i32(tracks.page >> l);
    let p = vec2<i32>(floor(vec2<f32>(i) / f32(size)));
    let slot = track_slot(p);
    if (slot == 0u) {
        return TRACK_EMPTY;
    }
    let s = slot - 1u;
    let corner = vec2<i32>(i32(s % tracks.cols), i32(s / tracks.cols)) * size;
    return textureLoad(track_atlas, corner + i - p * size, i32(l));
}

// Level `l` at world (x, z), bilinear between its texel centres. The four
// texels nearly always lie in one page (all but the last row and column of
// its texels), and then the page table is read once for them.
fn track_level(xz: vec2<f32>, l: u32) -> vec4<f32> {
    let t = tracks.texel * f32(1u << l);
    let u = xz / t - 0.5;
    let i = vec2<i32>(floor(u));
    let f = u - floor(u);
    let size = i32(tracks.page >> l);
    let p = vec2<i32>(floor(vec2<f32>(i) / f32(size)));
    let local = i - p * size;
    var a: vec4<f32>;
    var b: vec4<f32>;
    var c: vec4<f32>;
    var d: vec4<f32>;
    if (all(local < vec2<i32>(size - 1))) {
        let slot = track_slot(p);
        if (slot == 0u) {
            return TRACK_EMPTY;
        }
        let s = slot - 1u;
        let at = vec2<i32>(i32(s % tracks.cols), i32(s / tracks.cols)) * size + local;
        a = textureLoad(track_atlas, at, i32(l));
        b = textureLoad(track_atlas, at + vec2<i32>(1, 0), i32(l));
        c = textureLoad(track_atlas, at + vec2<i32>(0, 1), i32(l));
        d = textureLoad(track_atlas, at + vec2<i32>(1, 1), i32(l));
    } else {
        a = track_texel(i, l);
        b = track_texel(i + vec2<i32>(1, 0), l);
        c = track_texel(i + vec2<i32>(0, 1), l);
        d = track_texel(i + vec2<i32>(1, 1), l);
    }
    return mix(mix(a, b, f.x), mix(c, d, f.x), f.y);
}

// Whether any page lies within `reach` metres of world (x, z): the page
// under it, then only the neighbours it is that near to.
fn track_near(xz: vec2<f32>, reach: f32) -> bool {
    let pm = tracks.texel * f32(tracks.page);
    let at = xz / pm;
    let p = vec2<i32>(floor(at));
    if (track_slot(p) != 0u) {
        return true;
    }
    let r = reach / pm;
    let f = at - floor(at);
    // Toward the nearer side on each axis, when within reach of it
    let side = vec2<i32>(select(vec2<i32>(1), vec2<i32>(-1), f < vec2<f32>(0.5)));
    let near = select(1.0 - f, f, f < vec2<f32>(0.5)) < vec2<f32>(r);
    if (near.x && track_slot(p + vec2<i32>(side.x, 0)) != 0u) {
        return true;
    }
    if (near.y && track_slot(p + vec2<i32>(0, side.y)) != 0u) {
        return true;
    }
    return near.x && near.y && track_slot(p + side) != 0u;
}

// The tracks at a fragment: depth (metres), disturbance, and the depth's
// slope along x and z. `footprint` is the pixel's width on the ground in
// metres, taken where control flow is uniform.
struct TrackSample {
    depth: f32,
    churn: f32,
    slope: vec2<f32>,
};

fn track_sample(xz: vec2<f32>, footprint: f32) -> TrackSample {
    var out: TrackSample;
    out.depth = 0.0;
    out.churn = 0.0;
    out.slope = vec2<f32>(0.0);
    let last = f32(tracks.levels - 1u);
    let lod = clamp(log2(max(footprint / tracks.texel, 1.0e-6)), 0.0, last);
    let l0 = u32(floor(lod));
    // No page within the coarser level's bilinear reach: the fragment is
    // done, nearly always after one table texel
    if (!track_near(xz, tracks.texel * f32(2u << l0))) {
        return out;
    }
    var v = track_level(xz, l0);
    if (l0 + 1u < tracks.levels) {
        v = mix(v, track_level(xz, l0 + 1u), lod - f32(l0));
    }
    // Past the coarsest level a page is a pixel or less: fade out by then
    let fade = 1.0 - smoothstep(last - 1.0, last, log2(max(footprint / tracks.texel, 1.0e-6)));
    out.depth = v.r * tracks.depth * fade;
    out.churn = v.g * fade;
    out.slope = (v.ba * 255.0 - 128.0) / 127.0 * tracks.gradient_max * fade;
    return out;
}

// The pixel's size on the ground: taken at the top of a stage, where
// control flow is still uniform. The mean of its two sides, not the longer:
// at a grazing angle the longer runs metres down the slope, and a groove
// across it would blur away long before it is too thin to see.
fn track_footprint(world_pos: vec3<f32>) -> f32 {
    let dx = dpdx(world_pos.xz);
    let dy = dpdy(world_pos.xz);
    return sqrt(length(dx) * length(dy));
}

// The surface `N` leaned by the groove: the ground is y = H - depth, so its
// normal is (-dH/dx + dd/dx, 1, -dH/dz + dd/dz), N's own taken as the H part.
fn track_normal(N: vec3<f32>, t: TrackSample) -> vec3<f32> {
    let n = N / max(N.y, 0.2);
    return normalize(n + vec3<f32>(t.slope.x, 0.0, t.slope.y));
}

// Snow pressed down is denser and sees less of the sky: a little greyer and
// bluer down a groove's floor; churned snow a shade darker.
fn track_albedo(albedo: vec3<f32>, t: TrackSample) -> vec3<f32> {
    let pressed = clamp(t.depth / 0.015, 0.0, 1.0);
    let floor = mix(vec3<f32>(1.0), vec3<f32>(0.80, 0.86, 0.96), pressed);
    return albedo * floor * (1.0 - 0.08 * t.churn);
}

// Churned snow is rougher: its glints spread out.
fn track_roughness(roughness: f32, t: TrackSample) -> f32 {
    return mix(roughness, max(roughness, 0.9), 0.5 * t.churn);
}

@fragment
fn fs_tracked(in: VertexOutput) -> @location(0) vec4<f32> {
    let footprint = track_footprint(in.world_pos);
    let geo = normalize(in.normal);
    let albedo_plain = splat_albedo(in);
    let t = track_sample(in.world_pos.xz, footprint);
    let N = track_normal(geo, t);
    let albedo = track_albedo(albedo_plain, t);
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);
    let metallic = terrain.metallic;
    let roughness = track_roughness(max(terrain.roughness, 0.04), t);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let view_depth = length(transform.camera_pos - in.world_pos);

    // The geometric normal for the shadows' offset, the grooved one to shade
    var color = direct_light(in.world_pos, geo, N, V, albedo, f0, metallic, roughness,
        n_dot_v, view_depth, in.clip_position.xy);

    let sky_weight = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient;

    if (terrain.enable_tonemapping == 1u) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_layered_tracked(in: VertexOutput) -> @location(0) vec4<f32> {
    let footprint = track_footprint(in.world_pos);
    let geo = normalize(in.normal);
    let surface = layered_surface(in, geo);
    let t = track_sample(in.world_pos.xz, footprint);
    // Snow pressed down has lost its ripples: the layers' lean fades out
    let settled = normalize(mix(surface.normal, geo, clamp(t.depth / 0.02, 0.0, 1.0) * 0.85));
    let N = track_normal(settled, t);
    let albedo = track_albedo(surface.albedo, t);
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);
    let metallic = terrain.metallic;
    let roughness = track_roughness(surface.roughness, t);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let view_depth = length(transform.camera_pos - in.world_pos);

    var color = direct_light(in.world_pos, geo, N, V, albedo, f0, metallic, roughness,
        n_dot_v, view_depth, in.clip_position.xy);

    let sky_weight = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient;

    if (terrain.enable_tonemapping == 1u) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}
