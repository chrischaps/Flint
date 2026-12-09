// Impostors (#1892): every scattered tree of one kind past its handover
// distance as a card that turns to the camera, showing the model as it was
// baked from the four views nearest the camera's side
// (flint_pixels::impostor: a hemi-octahedral grid of orthographic views),
// lit by the sun from the baked normals. Six vertices a card, a card an
// instance. A card nearer than its band's start folds to nothing in the
// vertex stage.
//
// The camera's cards are the cull's (#1935, impostor_cull.wgsl): a draw a
// tile, indirect, each instance a tree of the tile's share of `visible`.
// They are drawn twice: `fs_impostor_depth` writes the depth of what the
// alpha test and the handover's dither keep, then `fs_impostor` again at
// `Equal`, so only the card in front is lit, once (a tie aside, which the
// lit draw's blend settles, mod.rs). The pre-pass off, `fs_impostor` alone.
// The position is `@invariant`, so both draws reach the same depth. A
// shadow layer draws the tiles in its view (`vs_impostor_shadow`).
//
// In front of this: the core's lights, light bindings, BRDF, shadows,
// direct light, tonemap, mesh vertex (the transform at group 0),
// lod_fade.wgsl and impostor_card.wgsl. Group 0 is the core's transform
// layout, written by the feature: the camera's view, or in a shadow view the
// cascade's; only `clip_of` reads it. The frame's eye and light are group
// 1's `frame`.

struct ImpostorInstance {
    // The tree's origin (world) and its uniform scale
    base: vec4<f32>,
    // cos and sin of its yaw about +Y, and its handover band (metres from
    // the camera to its origin: from, to)
    turn: vec4<f32>,
    // Its rank among its kind in 0..1 (fixed by its name), where its rule
    // starts thinning (metres; 0: never), and its tile's canopy (#1936; an
    // index into `canopy_tiles`, negative: none), then unused
    thin: vec4<f32>,
};

// What a kind's canopy (#1936, canopy.rs) looks like from each elevation:
// three a bin (colour and cover; the normals' mean, in the view's frame,
// and their spread; the unit normals' mean), then
// the share of the forest the kind's thinned cards keep at the handover's
// end, the kind's seed, unused and a tile's vertices; then the crowns: a
// cell's side, how much wider the kept cards draw, and a crown cone's
// radius and depth for a tree of scale 1 (canopy.rs `CanopyLook::crowns`)
struct CanopyLook {
    bins: array<vec4<f32>, 24>,
    misc: vec4<f32>,
    crowns: vec4<f32>,
};

// The elevations the look is baked at (canopy.rs `ELEVATIONS`)
const CANOPY_ELEVATIONS: f32 = 8.0;

@group(1) @binding(0) var<uniform> kind: ImpostorKind;
@group(1) @binding(1) var albedo_atlas: texture_2d<f32>;
@group(1) @binding(2) var normal_atlas: texture_2d<f32>;
@group(1) @binding(3) var atlas_sampler: sampler;
@group(1) @binding(4) var<storage, read> trees: array<ImpostorInstance>;

@group(1) @binding(5) var<uniform> frame: ImpostorFrame;
// The canopy (#1936): each tile's centre, each tile's vertices (two a
// vertex: position and area density, then the normal), and its look
@group(1) @binding(6) var<storage, read> canopy_tiles: array<vec4<f32>>;
@group(1) @binding(7) var<storage, read> canopy_vertices: array<vec4<f32>>;
@group(1) @binding(8) var<uniform> look: CanopyLook;

// The cull's trees, each tile's from its draw's offset (#1935)
@group(3) @binding(0) var<storage, read> visible: array<u32>;

struct CardOut {
    // Invariant: the depth pre-pass and the lit draw place a card's pixels
    // at the same depth to the bit, so the lit one's `Equal` holds
    @builtin(position) @invariant clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    // Where the card's point falls in each of the four views, in the view
    // (0..1 across it)
    @location(1) uv01: vec4<f32>,
    @location(2) uv23: vec4<f32>,
    // The four views, packed i + j * 256, and their weights
    @location(3) @interpolate(flat) frames: vec4<u32>,
    @location(4) @interpolate(flat) weights: vec4<f32>,
    // cos, sin of the yaw; how far through its handover the tree is, and
    // its tile through the handover to its canopy (#1936)
    @location(5) @interpolate(flat) turn_fade: vec4<f32>,
};

// How far through its handover to its canopy the tile of a tree whose
// canopy index is `index` is (#1936): 0 with none
fn canopy_of(index: f32) -> f32 {
    if (index < 0.0) {
        return 0.0;
    }
    return canopy_amount(canopy_tiles[u32(index)].xyz, frame.eye.xyz, frame.light.w);
}

// flint_pixels::impostor::hemi_oct_decode
fn hemi_oct_decode(e: vec2<f32>) -> vec3<f32> {
    let t = vec2<f32>(e.x + e.y, e.x - e.y) * 0.5;
    let y = 1.0 - abs(t.x) - abs(t.y);
    return normalize(vec3<f32>(t.x, y, t.y));
}

// flint_pixels::impostor::hemi_oct_encode, for a unit direction
fn hemi_oct_encode(d: vec3<f32>) -> vec2<f32> {
    let h = vec3<f32>(d.x, max(d.y, 0.0), d.z);
    let sum = max(abs(h.x) + h.y + abs(h.z), 1e-6);
    let p = vec2<f32>(h.x, h.z) / sum;
    return vec2<f32>(p.x + p.y, p.x - p.y);
}

// flint_pixels::impostor::frame_direction
fn frame_direction(i: u32, j: u32, n: f32) -> vec3<f32> {
    return hemi_oct_decode(vec2<f32>(
        (f32(i) + 0.5) / n * 2.0 - 1.0,
        (f32(j) + 0.5) / n * 2.0 - 1.0,
    ));
}

// flint_pixels::impostor::frame_basis: right, then up
fn basis_right(d: vec3<f32>) -> vec3<f32> {
    let r = cross(vec3<f32>(0.0, 1.0, 0.0), d);
    if (length(r) < 1e-6) {
        return vec3<f32>(1.0, 0.0, 0.0);
    }
    return normalize(r);
}

// A world vector in the model's space: the yaw undone
fn unturned(v: vec3<f32>, c: f32, s: f32) -> vec3<f32> {
    return vec3<f32>(c * v.x - s * v.z, v.y, s * v.x + c * v.z);
}

// Where `p` (model space, from the centre) along `v` falls in view `f`:
// the camera's ray through it met with the view's plane, in the view's
// 0..1 across
fn view_uv(p: vec3<f32>, v: vec3<f32>, frame: u32, n: f32) -> vec2<f32> {
    let i = frame & 255u;
    let j = frame >> 8u;
    let d = frame_direction(i, j, n);
    let right = basis_right(d);
    let up = cross(d, right);
    let q = p - v * (dot(p, d) / max(dot(v, d), 1e-3));
    let r = kind.center.w;
    return vec2<f32>(dot(q, right) / r, -dot(q, up) / r) * 0.5 + 0.5;
}

// One card: `facing` is the direction from the tree toward the eye (the
// camera, or the light)
fn card(vi: u32, ii: u32, facing_light: bool) -> CardOut {
    var out: CardOut;
    let tree = trees[ii];
    let origin = tree.base.xyz;
    let c = tree.turn.x;
    let s = tree.turn.y;
    // Still its mesh, or thinned out (impostor_card.wgsl's, which the cull
    // reads too)
    let shown = card_shown(origin, tree.turn.zw, tree.thin.xy, frame.eye.xyz, frame.light.w);
    let canopy = canopy_of(tree.thin.z);
    out.turn_fade = vec4<f32>(c, s, shown.fade, canopy);
    // Its tile wholly its canopy's too (#1936)
    if (!card_drawn(shown) || canopy >= 1.0) {
        // Folded to nothing, outside the view
        out.clip_position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    // The tree's scale along its own x, y and z
    let sized = card_sized(tree.base.w, shown);
    let wide = sized.x;
    let center = origin + turned(kind.center.xyz * sized, c, s);
    var v = normalize(frame.eye.xyz - center);
    if (facing_light) {
        v = normalize(frame.light.xyz);
    }
    let right = basis_right(v);
    let up = cross(v, right);
    // Two triangles: corners (-1,-1) (1,-1) (1,1), (-1,-1) (1,1) (-1,1)
    var corners = array<vec2<f32>, 6>(
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, -1.0),
        vec2<f32>(1.0, 1.0),
        vec2<f32>(-1.0, 1.0),
    );
    let k = corners[vi % 6u];
    // Cut to the model's box as the eye sees it (the box's outline along
    // the card's two axes, in the model's space), never past the views'
    // square: most of a side view's square is sky
    let ext = kind.extent.xyz * sized;
    let rl = abs(unturned(right, c, s));
    let ul = abs(unturned(up, c, s));
    let r = kind.center.w * wide;
    let half = vec2<f32>(min(dot(rl, ext), r), min(dot(ul, ext), r));
    let world = center + right * (k.x * half.x) + up * (k.y * half.y);
    out.world_pos = world;
    out.clip_position = clip_of(vec4<f32>(world, 1.0));

    // The four views round the eye's side, in the model's space
    let n = kind.params.x;
    let vl = unturned(v, c, s);
    let e = hemi_oct_encode(vl);
    let g = clamp((e * 0.5 + 0.5) * n - 0.5, vec2<f32>(0.0), vec2<f32>(n - 1.0));
    let g0 = floor(g);
    let f = g - g0;
    let i0 = u32(g0.x);
    let j0 = u32(g0.y);
    let last = u32(n) - 1u;
    let i1 = min(i0 + 1u, last);
    let j1 = min(j0 + 1u, last);
    out.frames = vec4<u32>(i0 + j0 * 256u, i1 + j0 * 256u, i0 + j1 * 256u, i1 + j1 * 256u);
    out.weights = vec4<f32>((1.0 - f.x) * (1.0 - f.y), f.x * (1.0 - f.y), (1.0 - f.x) * f.y, f.x * f.y);
    let p = unturned(world - center, c, s) / sized;
    out.uv01 = vec4<f32>(view_uv(p, vl, out.frames.x, n), view_uv(p, vl, out.frames.y, n));
    out.uv23 = vec4<f32>(view_uv(p, vl, out.frames.z, n), view_uv(p, vl, out.frames.w, n));
    return out;
}

// The camera's: the instance is the tile's `ii`th tree the cull kept (its
// share of `visible` is its count, then its trees)
@vertex
fn vs_impostor(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> CardOut {
    return card(vi, visible[1u + ii], false);
}

@vertex
fn vs_impostor_shadow(@builtin(vertex_index) vi: u32, @builtin(instance_index) ii: u32) -> CardOut {
    return card(vi, ii, true);
}

// A view's texel coordinate in the atlas, kept half a texel inside it
fn atlas_uv(frame: u32, uv: vec2<f32>, n: f32) -> vec2<f32> {
    let i = f32(frame & 255u);
    let j = f32(frame >> 8u);
    let texel = 1.0 / f32(textureDimensions(albedo_atlas).x);
    let edge = texel * n * 0.5;
    let inside = clamp(uv, vec2<f32>(edge), vec2<f32>(1.0 - edge));
    return (vec2<f32>(i, j) + inside) / n;
}

// 1 where the card's point lies inside the view, else 0
fn inside_view(uv: vec2<f32>) -> f32 {
    let lo = step(vec2<f32>(0.0), uv);
    let hi = step(uv, vec2<f32>(1.0));
    return lo.x * lo.y * hi.x * hi.y;
}

struct Blended {
    albedo: vec4<f32>,
    // Each view's atlas point (xy) and its weight times its coverage (z)
    at: array<vec4<f32>, 4>,
};

// The four views' colour blended by their weights where the point is
// inside them; and each view's atlas point and weight, for the normals
fn blended(in: CardOut) -> Blended {
    let n = kind.params.x;
    var uvs = array<vec2<f32>, 4>(in.uv01.xy, in.uv01.zw, in.uv23.xy, in.uv23.zw);
    var frames = array<u32, 4>(in.frames.x, in.frames.y, in.frames.z, in.frames.w);
    var weights = array<f32, 4>(in.weights.x, in.weights.y, in.weights.z, in.weights.w);
    var out: Blended;
    var colour = vec4<f32>(0.0);
    var total = 0.0;
    for (var k = 0u; k < 4u; k = k + 1u) {
        let uv = atlas_uv(frames[k], uvs[k], n);
        let w = weights[k] * inside_view(uvs[k]);
        let a = textureSample(albedo_atlas, atlas_sampler, uv);
        colour = colour + a * w;
        total = total + w;
        out.at[k] = vec4<f32>(uv, w * a.a, 0.0);
    }
    out.albedo = colour / max(total, 1e-4);
    return out;
}

// The normals' derivatives at each view's atlas point, taken while every
// pixel of the quad runs (before any discard)
struct Slopes {
    x: array<vec2<f32>, 4>,
    y: array<vec2<f32>, 4>,
};

fn slopes(b: Blended) -> Slopes {
    var out: Slopes;
    for (var k = 0u; k < 4u; k = k + 1u) {
        out.x[k] = dpdx(b.at[k].xy);
        out.y[k] = dpdy(b.at[k].xy);
    }
    return out;
}

// Whether the card keeps the pixel: its colour's alpha test, then the
// handover's dither (the mesh keeps the pixels this leaves, lod_fade.wgsl),
// and the same dither's other end for its tile's canopy (#1936), which
// keeps those under its amount
fn kept(in: CardOut, b: Blended) -> bool {
    let d = lod_dither(in.clip_position.xy);
    return b.albedo.a >= 0.5 && d < in.turn_fade.z && d >= in.turn_fade.w;
}

// The card's colour where it drew
fn lit(in: CardOut, b: Blended, g: Slopes) -> vec4<f32> {
    // The normals only where the card drew (most of a card is discarded
    // on its colour alone), at the derivatives the colour took
    var nl = vec3<f32>(0.0);
    for (var k = 0u; k < 4u; k = k + 1u) {
        let m = textureSampleGrad(normal_atlas, atlas_sampler, b.at[k].xy, g.x[k], g.y[k]);
        nl = nl + (m.xyz * 2.0 - 1.0) * b.at[k].z;
    }
    // The views' mean normal: its direction is lit, and its length (how
    // much the normals under the pixel agree, flint_pixels::impostor) is
    // the share of the direct light their mean N.L keeps
    let total = b.at[0].z + b.at[1].z + b.at[2].z + b.at[3].z;
    nl = nl / max(total, 1e-4);
    let agree = clamp(length(nl), 0.0, 1.0);
    if (agree < 1e-4) {
        nl = vec3<f32>(0.0, 1.0, 0.0);
    }
    let N = normalize(turned(normalize(nl), in.turn_fade.x, in.turn_fade.y));
    let albedo = b.albedo.rgb;
    let metallic = kind.params.y;
    let roughness = max(kind.params.z, 0.04);
    let V = normalize(frame.eye.xyz - in.world_pos);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let n_dot_v = max(dot(N, V), 0.001);
    let view_depth = length(in.world_pos - frame.eye.xyz);
    let Lo = direct_light(in.world_pos, N, N, V, albedo, f0, metallic, roughness, n_dot_v,
        view_depth, in.clip_position.xy) * agree;
    // The meshes' hemisphere ambient (pbr_surface.wgsl's `shade`)
    let hemisphere_mix = dot(N, vec3<f32>(0.0, 1.0, 0.0)) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, hemisphere_mix) * albedo;
    let color = ambient + Lo;
    if (frame.eye.w > 0.5) {
        return vec4<f32>(aces_filmic(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

// Tested and lit in one draw: the pre-pass off, and the lit draw after it
// at `Equal`. That draw tests the colour and the dither again: far off, a
// Depth32Float step is metres, so a card behind the one the pre-pass kept
// is often at the same depth, and where it was cut away it would pass
@fragment
fn fs_impostor(in: CardOut) -> @location(0) vec4<f32> {
    let b = blended(in);
    let g = slopes(b);
    if (!kept(in, b)) {
        discard;
    }
    return lit(in, b, g);
}

// The pre-pass: the depth of what the card keeps, and alpha 0 where it
// wins (only alpha is written): the mark the lit draw looks for
@fragment
fn fs_impostor_depth(in: CardOut) -> @location(0) vec4<f32> {
    let b = blended(in);
    if (!kept(in, b)) {
        discard;
    }
    return vec4<f32>(0.0);
}

// A shadow view: only whether the tree is there
@fragment
fn fs_impostor_shadow(in: CardOut) {
    let b = blended(in);
    if (b.albedo.a < 0.5) {
        discard;
    }
}

/// ---- The canopy (#1936) ----
//
// A tile's trees past its handover as one shell over their tops: a draw a
// run of tiles, an instance a tile, its vertices the tile's share of
// `canopy_vertices` (the index buffer is one tile's lattice). Under the
// shell each pixel's ray walks the crown cells (canopy.rs): a cell holds a
// tree with the kept forest's chance, a cone at a spot fixed in the world,
// as wide and as deep as the thinned cards cover from overhead and from
// the side, and the pixel is forest where the ray meets one. So the trees
// stand up seen across a valley, and stay where they are as the camera
// moves. Lit from the look the cards would show from the eye's elevation,
// as they are lit.

struct CanopyOut {
    @builtin(position) clip_position: vec4<f32>,
    @location(0) world_pos: vec3<f32>,
    @location(1) normal: vec3<f32>,
    // The trees' squared scales and the trees a square metre (0: no forest)
    @location(2) squares: f32,
    @location(3) trees: f32,
    // How far through its handover the tile is: the canopy keeps a pixel
    // while its dither threshold is under this
    @location(4) @interpolate(flat) fade: f32,
};

fn canopy_vertex(vi: u32, tile: u32) -> CanopyOut {
    var out: CanopyOut;
    out.fade = canopy_amount(canopy_tiles[tile].xyz, frame.eye.xyz, frame.light.w);
    let at = (tile * u32(look.misc.w) + vi) * 2u;
    let p = canopy_vertices[at];
    let n = canopy_vertices[at + 1u];
    out.world_pos = p.xyz;
    out.normal = n.xyz;
    out.squares = p.w;
    out.trees = n.w;
    if (out.fade <= 0.0) {
        // Still its cards: folded to nothing, outside the view
        out.clip_position = vec4<f32>(2.0, 2.0, 2.0, 1.0);
        return out;
    }
    out.clip_position = clip_of(vec4<f32>(p.xyz, 1.0));
    return out;
}

@vertex
fn vs_canopy(@builtin(vertex_index) vi: u32, @builtin(instance_index) tile: u32) -> CanopyOut {
    return canopy_vertex(vi, tile);
}

// The look from an eye `up` (the sine of its height over the horizon, as
// seen from the forest), between the two nearest baked elevations
struct Look {
    albedo: vec3<f32>,
    cover: f32,
    mean: vec3<f32>,
    spread: f32,
    unit: vec3<f32>,
};

fn look_at(up: f32) -> Look {
    let e = asin(clamp(up, 0.0, 1.0)) / 1.5707964 * (CANOPY_ELEVATIONS - 1.0);
    let i0 = min(u32(floor(e)), u32(CANOPY_ELEVATIONS) - 1u);
    let i1 = min(i0 + 1u, u32(CANOPY_ELEVATIONS) - 1u);
    let f = e - f32(i0);
    var out: Look;
    let a = mix(look.bins[i0 * 3u], look.bins[i1 * 3u], f);
    let b = mix(look.bins[i0 * 3u + 1u], look.bins[i1 * 3u + 1u], f);
    let c = mix(look.bins[i0 * 3u + 2u], look.bins[i1 * 3u + 2u], f);
    out.albedo = a.xyz;
    out.cover = a.w;
    out.mean = b.xyz;
    out.spread = b.w;
    out.unit = c.xyz;
    return out;
}

// A crown cell's spot and chance (pcg3d)
fn crown_hash(c: vec2<i32>, seed: u32) -> vec3<f32> {
    var h = vec3<u32>(bitcast<u32>(c.x), bitcast<u32>(c.y), seed) * 1664525u + 1013904223u;
    h.x = h.x + h.y * h.z;
    h.y = h.y + h.z * h.x;
    h.z = h.z + h.x * h.y;
    h = h ^ (h >> vec3<u32>(16u));
    h.x = h.x + h.y * h.z;
    h.y = h.y + h.z * h.x;
    h.z = h.z + h.x * h.y;
    return vec3<f32>(h >> vec3<u32>(8u)) / 16777216.0;
}

// The most crown cells a ray walks: past them it is taken to meet a crown
// with the chance the cells it has left would give
const CROWN_STEPS: i32 = 32;

// Whether a ray from `p` on the shell (its normal `normal`) going `dir`
// (unit, into the canopy) meets a crown among `trees` a square metre of
// `squares` squared scales, and how far down the crown it does: (1, share
// of the crown's depth) for a hit, 0 for none. The shell is taken as the
// plane through `p`, each tree's tip on it over its spot.
fn crown_hit(p: vec3<f32>, normal: vec3<f32>, dir: vec3<f32>, squares: f32, trees: f32) -> vec2<f32> {
    if (trees <= 1e-9) {
        return vec2<f32>(0.0);
    }
    let n = normalize(normal);
    let into = -dot(n, dir);
    if (into <= 1e-4) {
        return vec2<f32>(0.0);
    }
    let s = sqrt(squares / trees);
    let cell = look.crowns.x;
    let radius = s * look.crowns.y * look.crowns.z;
    let depth = s * look.crowns.w;
    let chance = trees * look.misc.x * cell * cell;
    let ny = max(n.y, 0.05);
    // The ray sinks under the shell by into / ny a metre of ray
    let t_end = depth * ny / into;
    // The shell's rise a metre across
    let rise = -n.xz / ny;
    let seed = u32(look.misc.y);
    // A cone stays inside its cell
    let margin = clamp(radius / cell, 0.0, 0.5);
    // Walk the cells under the ray's track (a cell a step, DDA)
    let g = p.xz / cell;
    let d = dir.xz;
    let ahead = d >= vec2<f32>(0.0);
    let safe = select(min(d, vec2<f32>(-1e-6)), max(d, vec2<f32>(1e-6)), ahead);
    let step_c = select(vec2<f32>(-1.0), vec2<f32>(1.0), ahead);
    var c = floor(g);
    // Metres of ray to leave the cell along each axis, and a cell's worth
    var t_next = (select(c, c + 1.0, ahead) - g) * cell / safe;
    let t_cell = cell / abs(safe);
    let across = max(dot(d, d), 1e-12);
    var t0 = 0.0;
    for (var i = 0; i < CROWN_STEPS; i = i + 1) {
        let t1 = min(min(t_next.x, t_next.y), t_end);
        let h = crown_hash(vec2<i32>(c), seed);
        if (h.z < chance) {
            let spot = (c + vec2<f32>(margin) + h.xy * (1.0 - 2.0 * margin)) * cell;
            let tip = p.y + dot(rise, spot - p.xz);
            // Where the track passes nearest the trunk, and the cell's
            // deepest point: the cone widens down, so one of them meets it
            // if any does
            let near = clamp(dot(spot - p.xz, d) / across, t0, t1);
            for (var k = 0; k < 2; k = k + 1) {
                let t = select(t1, near, k == 0);
                let at = p + dir * t;
                let down = tip - at.y;
                if (down >= 0.0 && down <= depth && length(at.xz - spot) < radius * down / depth) {
                    return vec2<f32>(1.0, down / depth);
                }
            }
        }
        if (t1 >= t_end) {
            return vec2<f32>(0.0);
        }
        t0 = t1;
        if (t_next.x < t_next.y) {
            c.x = c.x + step_c.x;
            t_next.x = t_next.x + t_cell.x;
        } else {
            c.y = c.y + step_c.y;
            t_next.y = t_next.y + t_cell.y;
        }
    }
    // The cells left, each crossed meeting a crown about the chance times
    // its width over the cell's
    let left = (t_end - t0) * sqrt(across) / cell;
    let miss = pow(clamp(1.0 - chance * radius / cell, 0.0, 1.0), left);
    let h = crown_hash(vec2<i32>(c) + vec2<i32>(7919, 104729), seed);
    if (h.z >= miss) {
        return vec2<f32>(1.0, 0.5);
    }
    return vec2<f32>(0.0);
}

// The canopy's colour: the look's colour lit as the cards' texels are,
// darker down a crown (`down`, its share of the crown's depth; a crown's
// mean as the look's). The texels' normals have a mean (in the eye's
// frame) and a spread; the mean of their direct light, each max(n . L, 0)
// for an unnormalized n (a card's light times its normal's length), is
// taken as for n . L spread evenly round its mean, and the light lit
// through a normal bent to give that much. The ambient is the unit
// normals' mean's hemisphere.
fn canopy_lit(in: CanopyOut, V: vec3<f32>, down: f32) -> vec4<f32> {
    let lk = look_at(V.y);
    let right = basis_right(V);
    let up = cross(V, right);
    let mean = right * lk.mean.x + up * lk.mean.y + V * lk.mean.z;
    let unit = right * lk.unit.x + up * lk.unit.y + V * lk.unit.z;
    let geo = normalize(in.normal);
    var N = geo;
    if (lights.directional_count > 0u) {
        let L = normalize(lights.directional_lights[0].direction);
        let mu = dot(mean, L);
        let a = lk.spread;
        var e = max(mu, 0.0);
        if (a > 1e-3 && abs(mu) < a) {
            e = (mu + a) * (mu + a) / (4.0 * a);
        }
        e = clamp(e, 0.0, 1.0);
        var t = mean - L * dot(mean, L);
        if (length(t) < 1e-4) {
            t = up - L * dot(up, L);
        }
        if (length(t) < 1e-4) {
            t = right - L * dot(right, L);
        }
        N = normalize(L * e + normalize(t) * sqrt(max(1.0 - e * e, 0.0)));
    }
    // A crown's area lies two thirds down it on the mean: 1.2 - 0.3 * 2/3
    let albedo = lk.albedo * (1.2 - 0.3 * down);
    let metallic = kind.params.y;
    let roughness = max(kind.params.z, 0.04);
    let f0 = mix(vec3<f32>(0.04), albedo, metallic);
    let n_dot_v = max(dot(N, V), 0.001);
    let view_depth = length(in.world_pos - frame.eye.xyz);
    let Lo = direct_light(in.world_pos, geo, N, V, albedo, f0, metallic, roughness, n_dot_v,
        view_depth, in.clip_position.xy);
    let hemisphere_mix = clamp(unit.y, -1.0, 1.0) * 0.5 + 0.5;
    let ambient = mix(lights.ambient_ground.rgb, lights.ambient_sky.rgb, hemisphere_mix) * albedo;
    let color = ambient + Lo;
    if (frame.eye.w > 0.5) {
        return vec4<f32>(aces_filmic(color), 1.0);
    }
    return vec4<f32>(color, 1.0);
}

@fragment
fn fs_canopy(in: CanopyOut) -> @location(0) vec4<f32> {
    // The cards keep the dither's other end (`kept`)
    if (in.trees <= 0.0 || lod_dither(in.clip_position.xy) >= in.fade) {
        discard;
    }
    let V = normalize(frame.eye.xyz - in.world_pos);
    let hit = crown_hit(in.world_pos, in.normal, -V, in.squares, in.trees);
    if (hit.x < 0.5) {
        discard;
    }
    return canopy_lit(in, V, hit.y);
}

// The farthest cascade's view (mod.rs): the crowns seen from the sun
@fragment
fn fs_canopy_shadow(in: CanopyOut) {
    let toward = normalize(frame.light.xyz);
    if (crown_hit(in.world_pos, in.normal, -toward, in.squares, in.trees).x < 0.5) {
        discard;
    }
}
