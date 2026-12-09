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
    // Its rank among its kind in 0..1 (fixed by its name) and where its
    // rule starts thinning (metres; 0: never), then unused
    thin: vec4<f32>,
};

@group(1) @binding(0) var<uniform> kind: ImpostorKind;
@group(1) @binding(1) var albedo_atlas: texture_2d<f32>;
@group(1) @binding(2) var normal_atlas: texture_2d<f32>;
@group(1) @binding(3) var atlas_sampler: sampler;
@group(1) @binding(4) var<storage, read> trees: array<ImpostorInstance>;

@group(1) @binding(5) var<uniform> frame: ImpostorFrame;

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
    // cos, sin of the yaw; how far through its handover the tree is
    @location(5) @interpolate(flat) turn_fade: vec4<f32>,
};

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
    out.turn_fade = vec4<f32>(c, s, shown.fade, 0.0);
    if (!card_drawn(shown)) {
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
// handover's dither (the mesh keeps the pixels this leaves, lod_fade.wgsl)
fn kept(in: CardOut, b: Blended) -> bool {
    return b.albedo.a >= 0.5 && lod_dither(in.clip_position.xy) < in.turn_fade.z;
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
