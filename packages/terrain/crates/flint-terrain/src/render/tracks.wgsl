// --- Tracks in the snow (#1987) -------------------------------------------
//
// A terrain with tracks over it draws through `fs_tracked` (or
// `fs_layered_tracked`), a module of its own: `source()` then this file. A
// terrain with none draws through `fs_main` and `fs_layered` as it always
// did, from the module it always had, so no frame without a track moves a
// byte. Nor does a chunk of a tracked terrain with no page near it (#2274):
// the CPU draws it through the plain stages too.
//
// The tracks are flint-geometry's `TrackField`, cut into pages of `page`
// texels on one lattice over the world: an atlas of every page over a drawn
// terrain (each with its mips, 64 texels down to 1), and the terrain's page
// table, a texel a page over its footprint holding the page's atlas slot
// plus one in its low 16 bits (0: no tracks there) and its cells in the
// high 16: 4 x 4 squares of 16 texels, a bit set where any texel of the
// square holds something (#2274). A texel is red the depth (a share of
// `depth` metres), green the disturbance, blue and alpha the depth's slope
// along x and z (GRADIENT_MAX metres a metre at 0 and 1, none at 128/255).
//
// The fragment reads them trilinearly: the two mip levels round the pixel's
// footprint, each bilinear by `textureLoad` through the page table (pages
// sit anywhere in the atlas, so the hardware's filter would reach into a
// neighbour slot). Before any of that, a pixel asks whether anything lies
// under the texels it would read, coarsely and then exactly:
//
// - Coarsely, by its vertices (#2274): `vs_tracked` tests the cells within
//   `reach` texels of each vertex, enough to hold every texel a fine pixel
//   (a footprint under FAST texels, so a coarser level at most 3, whose
//   bilinear read lies within 12 texels) anywhere in a triangle of it could
//   read, and hands the answer on interpolated. A pixel that reads anything
//   has all three of its vertices' answers 1, so one whose answer is under
//   a half stops there, with no texture read at all: on an integrated GPU
//   a table read and the arithmetic round it on every pixel cost as much
//   as the reads near the grooves.
// - Exactly: the table texel of the page under the coarser level's four
//   texels (two to four near a page's edge), stopping when none of the
//   cells under them is set. A mip texel is the rounded mean of the four
//   below, so it is empty wherever every finest texel under it is, and the
//   pixel would read nothing.
//
// A pixel stopped either way is shaded as the plain stage shades it, to the
// byte, with none of the groove's arithmetic. The rest read the table once
// a level, but where their four texels straddle two pages.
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
    // The page table's size in pages (its `textureDimensions`, which on an
    // integrated GPU is a sampler message of its own a pixel, #2274)
    table: vec2<i32>,
    // Level-0 texels round a vertex whose cells it tests: a fine pixel's
    // reach, the terrain's longest triangle edge and a margin (#2274)
    reach: i32,
    pad: i32,
};

@group(3) @binding(0)
var<uniform> tracks: TrackUniforms;
@group(3) @binding(1)
var track_table: texture_2d<u32>;
@group(3) @binding(2)
var track_atlas: texture_2d<f32>;

// What a texel nothing has stamped reads: no depth, level.
const TRACK_EMPTY: vec4<f32> = vec4<f32>(0.0, 0.0, 128.0 / 255.0, 128.0 / 255.0);

// The table texel of lattice page `p`: 0 where no page is.
fn track_held(p: vec2<i32>) -> u32 {
    let cell = p - tracks.first_page;
    if (any(cell < vec2<i32>(0)) || any(cell >= tracks.table)) {
        return 0u;
    }
    return textureLoad(track_table, cell, 0).r;
}

// The atlas slot of lattice page `p` plus one; 0 where no page is.
fn track_slot(p: vec2<i32>) -> u32 {
    return track_held(p) & 0xFFFFu;
}

// A page's side in level-0 texels is 64 (`tracks.page`, PAGE in Rust, held
// by a test), a cell's 16 (CELL), 4 cells a side (CELLS).
const TRACK_PAGE_SHIFT: u32 = 6u;
const TRACK_CELL_SHIFT: u32 = 4u;
const TRACK_CELLS: u32 = 4u;

// The bits of 4 x 4 cells for cells `lo..=hi` (each in 0..4): columns
// along x, rows along z.
fn track_cell_bits(lo: vec2<i32>, hi: vec2<i32>) -> u32 {
    let cols = insertBits(0u, 0xFu, u32(lo.x), u32(hi.x - lo.x + 1));
    let rows = insertBits(0u, 0xFFFFu, u32(lo.y) * TRACK_CELLS, u32(hi.y - lo.y + 1) * TRACK_CELLS);
    return cols * 0x1111u & rows;
}

// Whether page `p` holds anything in its cells under level-0 texels
// `lo..=hi` (on the world's lattice).
fn track_page_cells(p: vec2<i32>, lo: vec2<i32>, hi: vec2<i32>) -> bool {
    let held = track_held(p);
    let corner = p << vec2<u32>(TRACK_PAGE_SHIFT);
    let last = corner + (1 << TRACK_PAGE_SHIFT) - 1;
    let a = (max(lo, corner) - corner) >> vec2<u32>(TRACK_CELL_SHIFT);
    let b = (min(hi, last) - corner) >> vec2<u32>(TRACK_CELL_SHIFT);
    return ((held >> 16u) & track_cell_bits(a, b)) != 0u;
}

// Whether level-0 texels `lo..=hi` hold anything by the pages' cells: the
// page under `lo`, then the neighbours they reach (they span at most a
// page, so two a side). False where no page is.
fn track_occupied(lo: vec2<i32>, hi: vec2<i32>) -> bool {
    let p0 = lo >> vec2<u32>(TRACK_PAGE_SHIFT);
    let p1 = hi >> vec2<u32>(TRACK_PAGE_SHIFT);
    if (track_page_cells(p0, lo, hi)) {
        return true;
    }
    let two = p1 != p0;
    if (!any(two)) {
        return false;
    }
    if (two.x && track_page_cells(vec2<i32>(p1.x, p0.y), lo, hi)) {
        return true;
    }
    if (two.y && track_page_cells(vec2<i32>(p0.x, p1.y), lo, hi)) {
        return true;
    }
    return all(two) && track_page_cells(p1, lo, hi);
}

// Whether any cell under level-0 texels `lo..=hi` is set, however many
// pages they span: the vertex stage's test, once a vertex.
fn track_any(lo: vec2<i32>, hi: vec2<i32>) -> bool {
    let p0 = lo >> vec2<u32>(TRACK_PAGE_SHIFT);
    let p1 = hi >> vec2<u32>(TRACK_PAGE_SHIFT);
    for (var pz = p0.y; pz <= p1.y; pz = pz + 1) {
        for (var px = p0.x; px <= p1.x; px = px + 1) {
            if (track_page_cells(vec2<i32>(px, pz), lo, hi)) {
                return true;
            }
        }
    }
    return false;
}

// A fine pixel's footprint, in level-0 texels: under it the coarser level
// is at most 3, so its reads lie within 12 texels of the pixel.
const TRACK_FAST: f32 = 8.0;

// `VertexOutput` with each vertex's answer to whether a track lies within
// `tracks.reach` of it.
struct TrackedVertexOutput {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) normal: vec3<f32>,
    @location(1) world_pos: vec3<f32>,
    @location(2) uv: vec2<f32>,
    @location(3) track_near: f32,
};

// `vs_main`, its body as written there (a chunk drawn through the plain
// stages beside one drawn through these meets it at the same place), and
// whether any cell within `tracks.reach` texels holds something.
@vertex
fn vs_tracked(in: VertexInput) -> TrackedVertexOutput {
    var out: TrackedVertexOutput;
    let world_pos = world_of(vec4<f32>(in.position, 1.0));
    out.clip_position = clip_of(world_pos);
    out.clip_position.z += select(0.0, SKIRT_DEPTH, in.color.a < 0.5) * out.clip_position.w;
    out.normal = world_normal_of(in.normal);
    out.world_pos = world_pos.xyz;
    out.uv = in.uv;
    let c = vec2<i32>(floor(world_pos.xz / tracks.texel));
    out.track_near = select(0.0, 1.0, track_any(c - tracks.reach, c + tracks.reach));
    return out;
}

// The plain stages' input, from the tracked one's.
fn track_plain_input(in: TrackedVertexOutput) -> VertexOutput {
    return VertexOutput(in.clip_position, in.normal, in.world_pos, in.uv);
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

// The tracks at a fragment: depth (metres), disturbance, and the depth's
// slope along x and z; `read` false where nothing lies under the texels
// the pixel would read, and the rest are 0. `footprint` is the pixel's
// width on the ground in metres, taken where control flow is uniform.
struct TrackSample {
    depth: f32,
    churn: f32,
    slope: vec2<f32>,
    read: bool,
};

fn track_sample(xz: vec2<f32>, footprint: f32, near: f32) -> TrackSample {
    var out: TrackSample;
    out.depth = 0.0;
    out.churn = 0.0;
    out.slope = vec2<f32>(0.0);
    out.read = false;
    // A fine pixel whose vertices saw nothing near reads nothing
    if (near < 0.5 && footprint < TRACK_FAST * tracks.texel) {
        return out;
    }
    let last = f32(tracks.levels - 1u);
    let lod = clamp(log2(max(footprint / tracks.texel, 1.0e-6)), 0.0, last);
    let l0 = u32(floor(lod));
    // Nothing under the four texels the coarser level reads (they hold the
    // finer level's): the fragment is done, nearly always after one table
    // texel
    let l1 = min(l0 + 1u, tracks.levels - 1u);
    let i1 = vec2<i32>(floor(xz / (tracks.texel * f32(1u << l1)) - 0.5));
    let lo = i1 << vec2<u32>(l1);
    if (!track_occupied(lo, lo + (vec2<i32>(2) << vec2<u32>(l1)) - 1)) {
        return out;
    }
    out.read = true;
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

// `fs_main` with the groove laid over it where one is near; anywhere else
// `fs_main` to the byte.
@fragment
fn fs_tracked(tracked: TrackedVertexOutput) -> @location(0) vec4<f32> {
    let in = track_plain_input(tracked);
    let footprint = track_footprint(in.world_pos);
    let geo = normalize(in.normal);
    var albedo = splat_albedo(in);
    var roughness = max(terrain.roughness, 0.04);
    var N = geo;
    let t = track_sample(in.world_pos.xz, footprint, tracked.track_near);
    if (t.read) {
        N = track_normal(geo, t);
        albedo = track_albedo(albedo, t);
        roughness = track_roughness(roughness, t);
    }
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);
    let metallic = terrain.metallic;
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

// `fs_layered` with the groove laid over it where one is near; anywhere
// else `fs_layered` to the byte.
@fragment
fn fs_layered_tracked(tracked: TrackedVertexOutput) -> @location(0) vec4<f32> {
    let in = track_plain_input(tracked);
    let footprint = track_footprint(in.world_pos);
    let geo = normalize(in.normal);
    let surface = layered_surface(in, geo);
    var N = surface.normal;
    var albedo = surface.albedo;
    var roughness = surface.roughness;
    let t = track_sample(in.world_pos.xz, footprint, tracked.track_near);
    if (t.read) {
        // Snow pressed down has lost its ripples: the layers' lean fades out
        let settled = normalize(mix(surface.normal, geo, clamp(t.depth / 0.02, 0.0, 1.0) * 0.85));
        N = track_normal(settled, t);
        albedo = track_albedo(surface.albedo, t);
        roughness = track_roughness(surface.roughness, t);
    }
    let V = normalize(transform.camera_pos - in.world_pos);
    let n_dot_v = max(dot(N, V), 0.0);
    let metallic = terrain.metallic;
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let view_depth = length(transform.camera_pos - in.world_pos);

    var color = direct_light(in.world_pos, geo, N, V, albedo, f0, metallic, roughness,
        n_dot_v, view_depth, in.clip_position.xy);
    // Pressed or churned snow has lost its crystals' faces (#2425)
    let kept = (1.0 - t.churn) * (1.0 - 0.8 * clamp(t.depth / 0.015, 0.0, 1.0));
    color += snow_glints(in.world_pos, geo, N, V, view_depth, footprint, surface.sparkle * kept);

    let sky_weight = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, sky_weight) * albedo;
    color = color + ambient;

    if (terrain.enable_tonemapping == 1u) {
        color = aces_filmic(color);
    }
    return vec4<f32>(color, 1.0);
}
