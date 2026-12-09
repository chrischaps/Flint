// What the cards' draw and their cull (#1935) read alike: a kind, the
// frame, and how much of a tree's card a camera sees (its handover and its
// thinning), so the cull leaves out exactly the cards the vertex stage
// folds away. After lod_fade.wgsl.

struct ImpostorKind {
    // The model's centre (model space) and the card's half side
    center: vec4<f32>,
    // Views a side, metallic, roughness, and where its canopy's handover
    // starts (#1936; metres from the camera to a tile's centre)
    params: vec4<f32>,
    // The model's box's half extents round `center` (model space), and
    // where the canopy's handover ends (its start or less: no canopy)
    extent: vec4<f32>,
};

struct ImpostorFrame {
    // The camera's position, and 1 in w when the lit stage tonemaps
    eye: vec4<f32>,
    // Toward the sun whose cascades the cards cast into, and in w the
    // renderer's draw-distance scale, which every band is taken at (the
    // meshes' `lod.draw_distance` is)
    light: vec4<f32>,
};

// The most a thinned forest's survivors widen
const MAX_WIDEN: f32 = 1.5;

// How far under its rank a tree's keep falls, as a share, while it shrinks
// away: whole while the keep is at least its rank, gone at rank / 1.3
const THIN_SHRINK: f32 = 0.3;

// A model-space vector in the world, turned by the yaw (the transform's
// rotation about +Y: x' = c x + s z, z' = -s x + c z)
fn turned(v: vec3<f32>, c: f32, s: f32) -> vec3<f32> {
    return vec3<f32>(c * v.x + s * v.z, v.y, -s * v.x + c * v.z);
}

// How a tree shows from an eye: how far through its handover it is (0:
// still its mesh), the share of its forest kept there, and how much of
// this tree is left as it thins away (0: none)
struct CardShown {
    fade: f32,
    keep: f32,
    shown: f32,
};

// A tree at `origin` with its handover `band` and `thin` (rank, where its
// rule starts thinning), seen from `eye` at the draw-distance `scale`.
// Thinned with distance (grass's rule, #1788): past `thin` the forest keeps
// the share thin / distance of its trees by rank, a tree whole while the
// keep is at least its rank and shrinking away as it falls THIN_SHRINK
// under it, and the ones kept widen to cover what it did
fn card_shown(origin: vec3<f32>, band: vec2<f32>, thin: vec2<f32>, eye: vec3<f32>, scale: f32) -> CardShown {
    var out: CardShown;
    let dist = length(origin - eye);
    out.fade = lod_fade_amount(dist, band * scale);
    let thin_from = thin.y * scale;
    out.keep = 1.0;
    out.shown = 1.0;
    if (thin_from > 0.0) {
        out.keep = min(1.0, thin_from / max(dist, 1e-3));
        out.shown = clamp((out.keep * (1.0 + THIN_SHRINK) - thin.x) / (out.keep * THIN_SHRINK), 0.0, 1.0);
    }
    return out;
}

// Whether the card is drawn at all: past its band's start, not thinned out
fn card_drawn(s: CardShown) -> bool {
    return s.fade > 0.0 && s.shown > 0.0;
}

// How far through its handover to its canopy (#1936) a tile whose centre
// is `centre` is, from `eye` at the draw-distance `scale`: 0 all cards, 1
// all canopy. The cards keep a pixel while its dither threshold is at
// least this, the canopy the rest.
fn canopy_amount(centre: vec3<f32>, eye: vec3<f32>, scale: f32) -> f32 {
    return lod_fade_amount(length(centre - eye), vec2<f32>(kind.params.w, kind.extent.w) * scale);
}

// The card's size along the tree's own x, y and z, for a tree of `scale`
fn card_sized(scale: f32, s: CardShown) -> vec3<f32> {
    let tall = scale * s.shown;
    let wide = tall * min(inverseSqrt(s.keep), MAX_WIDEN);
    return vec3<f32>(wide, tall, wide);
}
