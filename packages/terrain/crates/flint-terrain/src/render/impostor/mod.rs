//! Impostors for distant trees (#1892): a render feature that draws every
//! scattered tree of a kind past its handover distance as one card a tree,
//! in one instanced draw a kind, with no item and no entity walked.
//!
//! **A kind** is a model a scatter rule with an `impostor` places: its
//! atlas ([`bake::atlas_of`], baked on the CPU on first load and kept on
//! the disk by the model's bytes), its material's metal and roughness, and
//! every placement as an [`ImpostorInstance`] (origin, scale, yaw and its
//! handover band), uploaded once at the bind, grouped into [`TILE`]-metre
//! squares of ground. Nothing is written a tree a frame: the vertex stage
//! folds away a card nearer than its band's start.
//!
//! **Each camera draws the tiles nearest first** ([`Tile`], at `camera`):
//! those in its view and not wholly nearer than their trees' bands start,
//! sorted by distance, a draw a tile. Alpha-tested cards discard, so their
//! depth is written late; drawn far first, every nearer card shaded over
//! the farther ones (50,000 pines from the Mountain's lip cost 2.8 ms over
//! the bare slope in placement order). Near first, the depth test turns
//! the hidden ones away before they shade. The CPU's share is a frustum
//! test and a sort of a few hundred tiles.
//!
//! **The GPU culls each tree** (#1935): before the shadows a compute pass
//! (`impostor_cull.wgsl`) takes every tree of a kind and keeps those whose
//! card is drawn from the eye (its band and thinning: the vertex stage's
//! own test, `impostor_card.wgsl`), inside the camera's view, and not
//! behind the depth the last frame drew there, as the camera that drew it
//! saw it (a max-depth pyramid built after the scene pass,
//! `impostor_hiz.wgsl`, kept a view, [`DepthPyramid`]). Each tree kept goes
//! into its tile's share of a list, counted into the tile's indirect draw,
//! so the tiles keep their order and each draws only what it shows. A
//! camera that moved more than [`OCCLUSION_STEP`] since the pyramid's, a
//! new view or a new size reads no pyramid that frame. The shadow cascades
//! draw every tree of the tiles in their own frustum (the CPU's test).
//!
//! **Each pixel is lit once** (#1935): the cards are drawn twice, first
//! into depth alone (the alpha test and the handover's dither; only alpha
//! is written, 0, the pixel's mark), then lit at `Equal`, so a card a
//! nearer one covers is never shaded: the early depth test turns it away
//! before the shading. The lit draw tests alpha and dither again, since a
//! far card behind the kept one is often at the same depth (a Depth32Float
//! step is metres at 2 km) and where it was cut away it would pass; of
//! the cards still tied, its blend keeps the first lit, which is the one
//! the depth test kept in one draw. The position is `@invariant`, so both
//! draws put a pixel at the same depth to the bit (it moves a tie between
//! two cards here and there against #1892's frame, never a card's
//! outline: 0.19% of the pixels from the bench's lip).
//!
//! **The handover** is lod_fade.wgsl's: the tree's mesh (a `lod.fade`
//! copy of the core's instanced draw) keeps a pixel while the pixel's
//! dither threshold is at least how far through the band the tree is, and
//! the card takes the rest, so across the band the two trade pixels and
//! neither pops.
//!
//! **Past a rule's `tile` a tile is one canopy** (#1936, [`canopy`]): a
//! shell over its trees' crowns, baked at the bind from them (a far ring's
//! from its recipe's density, with no placement), which takes the tile's
//! pixels from its cards over the same dither, a tile at a time, by the
//! camera's distance to the tile's centre. A tile wholly its canopy's is
//! skipped by the cull before any tree is looked at, so the far forest
//! costs its tiles, not its trees.
//!
//! Its places:
//!
//! | place | label | what |
//! |---|---|---|
//! | `BeforeShadows` | `Impostors` | the frame's eye and the sun's direction into the one uniform every draw of the frame reads (a buffer holds its last write when the frame is submitted, so they are written once, before anything draws), then the camera's cull |
//! | `InShadows` | `Impostors` | the cards facing the sun into each of its cascades, only where they are impostors (the mesh casts until its draw distance), the tiles in the cascade's view; the canopies into the farthest cascade alone |
//! | `Scene(Opaque(20))` | `Impostors` | the canopies (`Forest tiles`, a draw a kind), then the cards, after the opaque meshes (so a near mesh's depth saves their fill): each kind's depth, then each kind lit, a listed draw each |
//! | `AfterScene` | `Impostor Hi-Z` | the depth pyramid the next frame's cull reads, from the scene's depth |

pub mod bake;
pub mod canopy;

use bytemuck::{Pod, Zeroable};
use flint_ecs::FlintWorld;
use flint_render::feature::*;
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::TrustedShader;
use std::sync::Arc;

/// The feature's name, and its capture section's.
pub const NAME: &str = "impostors";

/// Its places' one label: F2, a GPU debugger's groups, the pass knobs and
/// the frame's description.
const LABEL: &str = "Impostors";

/// The depth pyramid's label (#1935).
const PYRAMID_LABEL: &str = "Impostor Hi-Z";

/// The pre-pass's listed draws (#1935): what F2 and the description call
/// a kind's depth draw.
const DEPTH_LABEL: &str = "Impostor depth";

/// The canopies' listed draws (#1936).
const CANOPY_LABEL: &str = "Forest tiles";

/// The shadow layer a canopy casts into (#1936): the sun's farthest
/// cascade, the only one that reaches where the canopies start.
const FARTHEST_CASCADE: usize = flint_render::CASCADE_COUNT - 1;

static PLACES: [PlaceAt; 4] = [
    PlaceAt {
        place: Place::BeforeShadows,
        label: LABEL,
    },
    PlaceAt {
        place: Place::InShadows,
        label: LABEL,
    },
    PlaceAt {
        place: Place::Scene(Band::Opaque(20)),
        label: LABEL,
    },
    PlaceAt {
        place: Place::AfterScene,
        label: PYRAMID_LABEL,
    },
];

/// The feature's module: the meshes' lighting and vertex side from the
/// core's prelude, the handover's dither, then its own stages.
pub fn source() -> String {
    use flint_render::wgsl::*;
    compose(&[
        LIGHTS,
        LIGHT_BINDINGS,
        BRDF,
        SHADOWS,
        DIRECT_LIGHT,
        TONEMAP,
        MESH_VERTEX,
        LOD_FADE,
        CARD,
        include_str!("impostor_shader.wgsl"),
    ])
}

/// What the cards' draw and their cull read alike (#1935).
const CARD: &str = include_str!("impostor_card.wgsl");

/// The cull's module (#1935): the handover's amount, the card, the cull.
pub fn cull_source() -> String {
    use flint_render::wgsl::*;
    compose(&[LOD_FADE, CARD, include_str!("impostor_cull.wgsl")])
}

/// The depth pyramid's module (#1935).
pub fn pyramid_source() -> String {
    include_str!("impostor_hiz.wgsl").to_string()
}

/// One tree as the cards read it (`ImpostorInstance` in the WGSL).
#[repr(C)]
#[derive(Copy, Clone, Debug, PartialEq, Pod, Zeroable)]
pub struct ImpostorInstance {
    /// Its origin in the world, and its uniform scale.
    pub base: [f32; 4],
    /// cos and sin of its yaw about +Y, and its handover band: metres from
    /// the camera to its origin where the card starts and finishes taking
    /// over. A band that always holds (`[-2, -1]`, [`ALWAYS`]) is a tree
    /// drawn only as its card.
    pub turn: [f32; 4],
    /// Its rank among its kind (0..1, from its name, so it keeps it while
    /// the forest round it changes) and the distance its rule starts
    /// thinning at (0: never; [`ImpostorInstance::thinned`]), then unused.
    pub thin: [f32; 4],
}

/// Shadow layers with a view of their own: the sun's cascades come first
/// (flint-render's `shadow::SHADOW_LAYERS` has the spot's and point's
/// after them, which the cards never cast into).
const SHADOW_VIEWS: usize = 4;

/// A tile's side, in metres: the squares of ground a kind's trees are
/// grouped in, which a camera culls and orders.
pub const TILE: f32 = 128.0;

/// A far ring's tile side (#1944): its cards stand kilometres off, where a
/// 128 m square is a few pixels, and a tile in view is a draw. The
/// scatter's, whose far cards stop a tile past the canopy's band (#1936).
pub use crate::scatter::FAR_TILE;

/// The band of a tree with no mesh: past its end from anywhere.
pub const ALWAYS: [f32; 2] = [-2.0, -1.0];

impl ImpostorInstance {
    /// A tree at `origin` (world), `scale`, turned `yaw_degrees` about +Y,
    /// handed over between `band[0]` and `band[1]` metres.
    pub fn new(origin: [f32; 3], scale: f32, yaw_degrees: f32, band: [f32; 2]) -> Self {
        let (s, c) = yaw_degrees.to_radians().sin_cos();
        Self {
            base: [origin[0], origin[1], origin[2], scale],
            turn: [c, s, band[0], band[1]],
            thin: [0.0, 0.0, -1.0, 0.0],
        }
    }

    /// Thinned past `from` metres (times the draw-distance scale): kept
    /// while `rank` (0..1) is under `from / distance`, as the shader does.
    pub fn thinned(mut self, rank: f32, from: f32) -> Self {
        self.thin = [rank.clamp(0.0, 1.0), from.max(0.0), self.thin[2], 0.0];
        self
    }

    /// How much of the tree a camera `distance` metres off draws (0: none,
    /// 1: whole) and how much wider than its scale: the shader's thinning.
    pub fn shown_at(&self, distance: f32) -> (f32, f32) {
        let [rank, from, ..] = self.thin;
        if from <= 0.0 {
            return (1.0, 1.0);
        }
        let keep = (from / distance.max(1e-3)).min(1.0);
        let shown = ((keep * (1.0 + THIN_SHRINK) - rank) / (keep * THIN_SHRINK)).clamp(0.0, 1.0);
        (shown, (1.0 / keep.sqrt()).min(MAX_WIDEN))
    }
}

/// How far under its rank a tree's keep falls, as a share, while it
/// shrinks away (the shader's `THIN_SHRINK`): whole while the keep is at
/// least its rank, gone at rank / 1.3. The scatter's, which a far ring's
/// placing reads too (#1944).
pub use crate::scatter::THIN_SHRINK;

/// The most a thinned forest's survivors widen (the shader's `MAX_WIDEN`).
pub const MAX_WIDEN: f32 = 1.5;

/// A kind's uniforms (`ImpostorKind`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct KindUniforms {
    center: [f32; 4],
    params: [f32; 4],
    extent: [f32; 4],
}

/// The frame's eye and light (`ImpostorFrame`).
#[repr(C)]
#[derive(Copy, Clone, Debug, Default, PartialEq, Pod, Zeroable)]
struct FrameUniforms {
    eye: [f32; 4],
    light: [f32; 4],
}

/// A camera's cull (`CullView` in the WGSL, #1935): the camera the depth
/// pyramid was drawn from, this one's planes, and the pyramid's size,
/// levels and whether to read it.
#[repr(C)]
#[derive(Copy, Clone, Debug, Pod, Zeroable)]
struct CullView {
    last_view_proj: [[f32; 4]; 4],
    planes: [[f32; 4]; 6],
    pyramid: [f32; 4],
}

/// The cull's uniforms a camera of a submission takes, each at its own
/// offset (a split view draws two cameras into one submission, and a buffer
/// holds only its last write by then).
const CULL_SLOTS: u64 = 8;

/// One slot's bytes: WebGPU's uniform offset alignment, at most.
const CULL_SLOT: u64 = 256;

/// The most workgroups a dispatch's side holds (WebGPU's limit): the cull
/// lays a kind's tiles in rows of it.
const MAX_GROUPS: u32 = 65535;

/// The pyramid's threads a workgroup, a side (`impostor_hiz.wgsl`).
const PYRAMID_GROUP: u32 = 8;

/// How far a camera may have moved since the frame whose depth the cull
/// reads, in metres, and still cull by it: occlusion seen from there is
/// occlusion here only while the eye has barely moved (a turn changes none
/// of it). Past it, as at a cut, the frame culls by its view alone.
pub const OCCLUSION_STEP: f32 = 5.0;

/// Where each tile's share of the cull's list starts, how long the list
/// is, and the most any share holds: each share the tile's count and then
/// as many entries as its trees, starting at a multiple of `align` entries
/// (the storage offset a draw binds the list at), and the list long enough
/// that a binding as wide as the widest share fits at every tile's start.
pub fn tile_shares(tiles: &[Tile], align: u32) -> (Vec<u32>, u32, u32) {
    let align = align.max(1);
    let mut first = Vec::with_capacity(tiles.len());
    let (mut at, mut widest) = (0u32, 1u32);
    for t in tiles {
        first.push(at);
        let n = 1 + t.range.end - t.range.start;
        widest = widest.max(n);
        at += n.div_ceil(align) * align;
    }
    let len = first.last().map_or(0, |&f| f) + widest;
    (first, len, widest)
}

/// The runs of trees a shadow view draws (#1935): the tiles in its
/// `frustum`, less those every tree of which is still its mesh from `eye`
/// (at the draw-distance `scale`), neighbours in the trees' order joined
/// into one range.
pub fn shadow_runs(
    tiles: &[Tile],
    eye: [f32; 3],
    frustum: &flint_render::Frustum,
    scale: f32,
    mut run: impl FnMut(std::ops::Range<u32>),
) {
    let mut open: Option<std::ops::Range<u32>> = None;
    for t in tiles {
        if !frustum.aabb_visible(t.min, t.max) || all_meshes(t, eye, scale) {
            continue;
        }
        match &mut open {
            Some(r) if r.end == t.range.start => r.end = t.range.end,
            _ => {
                if let Some(r) = open.replace(t.range.clone()) {
                    run(r);
                }
            }
        }
    }
    if let Some(r) = open {
        run(r);
    }
}

/// Whether every tree of `t` is still its mesh from `eye`: the box's
/// farthest point nearer than the least band start (times `scale`).
fn all_meshes(t: &Tile, eye: [f32; 3], scale: f32) -> bool {
    let far: f32 = eye
        .iter()
        .zip(t.min)
        .zip(t.max)
        .map(|((e, lo), hi)| {
            let f = (e - lo).abs().max((hi - e).abs());
            f * f
        })
        .sum();
    t.from >= 0.0 && far.sqrt() < t.from * scale
}

/// A view's depth pyramid (#1935): the farthest depth under each texel,
/// level 0 half the scene's depth, made after the scene pass for the next
/// frame's cull, with the camera that drew it.
struct DepthPyramid {
    /// The scene depth's size it was made for.
    size: (u32, u32),
    levels: u32,
    texture: wgpu::Texture,
    /// The first level's group, over the scene's depth view (made again
    /// when the view is another), and the one storage view it writes.
    first: Option<(wgpu::TextureView, wgpu::BindGroup)>,
    first_level: wgpu::TextureView,
    /// Level `l + 1` from level `l`.
    down: Vec<wgpu::BindGroup>,
    /// The cull's group 1: the uniform slots and every level.
    cull: wgpu::BindGroup,
    /// The camera that drew the depth it holds (view-projection, eye):
    /// `None` until it holds one.
    drawn: Option<([[f32; 4]; 4], [f32; 3])>,
}

/// What a kind is made of before it reaches the GPU.
pub struct ImpostorKind {
    /// The model, as its trees' `model.asset` names it.
    pub model: String,
    pub atlas: bake::Atlas,
    pub trees: Vec<ImpostorInstance>,
    /// A far ring's trees (#1944): cast no shadow (the ring casts none),
    /// grouped in [`FAR_TILE`] squares.
    pub far: bool,
    /// Its forest tiles past a distance (#1936), if its rule says `tile`.
    pub canopy: Option<KindCanopy>,
}

/// A kind's canopies (#1936): the handover band (metres from the camera to
/// a tile's centre, times the draw-distance scale), every tile's shell
/// (keyed as the cards' tiles are, in squares of the kind's side), and its
/// look.
pub struct KindCanopy {
    pub band: [f32; 2],
    pub tiles: Vec<canopy::CanopyTile>,
    pub look: canopy::CanopyLook,
}

/// A kind's canopies on the GPU (#1936).
struct GpuCanopy {
    band: [f32; 2],
    /// Each tile's centre and box, by index
    tiles: Vec<([f32; 3], [f32; 3], [f32; 3])>,
    /// This camera's runs of tiles to draw, nearest first
    runs: Vec<std::ops::Range<u32>>,
    indices: CountedBuffer,
    index_count: u32,
    /// The vertices and look (the centres are the kind's group's too)
    _buffers: [CountedBuffer; 2],
}

/// The runs of canopy tiles a camera at `eye` draws (#1936): those in
/// `frustum` at least as far as the band's start (less a metre, so a tile
/// the GPU starts on is never left out; the vertex stage folds what is
/// nearer), neighbours by index joined, nearest run first.
pub fn canopy_runs(
    tiles: &[([f32; 3], [f32; 3], [f32; 3])],
    band: [f32; 2],
    eye: [f32; 3],
    frustum: &flint_render::Frustum,
    scale: f32,
) -> Vec<std::ops::Range<u32>> {
    let start = band[0] * scale - 1.0;
    let mut runs: Vec<(f32, std::ops::Range<u32>)> = Vec::new();
    for (i, (centre, min, max)) in tiles.iter().enumerate() {
        let d = distance(*centre, eye);
        if d < start || !frustum.aabb_visible(*min, *max) {
            continue;
        }
        let i = i as u32;
        match runs.last_mut() {
            Some((near, r)) if r.end == i => {
                r.end = i + 1;
                *near = near.min(d);
            }
            _ => runs.push((d, i..i + 1)),
        }
    }
    runs.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.start.cmp(&b.1.start)));
    runs.into_iter().map(|(_, r)| r).collect()
}

fn distance(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

/// Whether a tile's canopy, its centre `centre`, has wholly taken over
/// from its cards for a camera at `eye` (#1936), with a metre to spare so
/// the GPU never draws a card the CPU left out.
pub fn past_canopy(centre: Option<[f32; 3]>, band: [f32; 2], eye: [f32; 3], scale: f32) -> bool {
    centre.is_some_and(|c| band[1] > band[0] && distance(c, eye) > band[1] * scale + 1.0)
}

/// A square of ground's trees of one kind: a range of its instances, the
/// box their cards fill, and the nearest any of them starts its handover.
#[derive(Clone, Debug, PartialEq)]
pub struct Tile {
    pub range: std::ops::Range<u32>,
    pub min: [f32; 3],
    pub max: [f32; 3],
    /// The least band start of its trees (negative for cards alone): a
    /// camera nearer than this to every point of the box draws none of it.
    pub from: f32,
}

/// `trees` ordered by their [`TILE`] square (row by row in z, then x, each
/// keeping their order) and each square's [`Tile`]: a card reaches `reach`
/// times its tree's scale from its origin, `center_y` up.
pub fn tile(trees: &mut [ImpostorInstance], reach: f32, center_y: f32) -> Vec<Tile> {
    tile_by(trees, reach, center_y, TILE)
}

/// [`tile`] in squares of `side` metres.
pub fn tile_by(trees: &mut [ImpostorInstance], reach: f32, center_y: f32, side: f32) -> Vec<Tile> {
    let key = |t: &ImpostorInstance| {
        (
            (t.base[2] / side).floor() as i64,
            (t.base[0] / side).floor() as i64,
        )
    };
    trees.sort_by_key(key);
    let mut tiles: Vec<Tile> = Vec::new();
    let mut last = None;
    for (i, t) in trees.iter().enumerate() {
        let k = key(t);
        let s = t.base[3];
        let (lo, hi) = (
            [
                t.base[0] - reach * s,
                t.base[1] + (center_y - reach) * s,
                t.base[2] - reach * s,
            ],
            [
                t.base[0] + reach * s,
                t.base[1] + (center_y + reach) * s,
                t.base[2] + reach * s,
            ],
        );
        if last != Some(k) {
            tiles.push(Tile {
                range: i as u32..i as u32,
                min: lo,
                max: hi,
                from: f32::INFINITY,
            });
            last = Some(k);
        }
        let tile = tiles.last_mut().expect("pushed");
        tile.range.end = i as u32 + 1;
        for a in 0..3 {
            tile.min[a] = tile.min[a].min(lo[a]);
            tile.max[a] = tile.max[a].max(hi[a]);
        }
        tile.from = tile.from.min(t.turn[2]);
    }
    tiles
}

/// The tiles a camera at `eye` draws, nearest first: in `frustum`, and not
/// all of them nearer than their trees' bands start (times `scale`).
pub fn tiles_in_order(
    tiles: &[Tile],
    eye: [f32; 3],
    frustum: &flint_render::Frustum,
    scale: f32,
) -> Vec<u32> {
    let mut drawn: Vec<(f32, u32)> = tiles
        .iter()
        .enumerate()
        .filter(|(_, t)| frustum.aabb_visible(t.min, t.max))
        // Every tree in it still its mesh: nothing to draw
        .filter(|(_, t)| !all_meshes(t, eye, scale))
        .map(|(i, t)| {
            let near: f32 = eye
                .iter()
                .zip(t.min)
                .zip(t.max)
                .map(|((e, lo), hi)| {
                    let n = (lo - e).max(0.0).max(e - hi);
                    n * n
                })
                .sum();
            (near.sqrt(), i as u32)
        })
        .collect();
    drawn.sort_by(|a, b| a.0.total_cmp(&b.0).then(a.1.cmp(&b.1)));
    drawn.into_iter().map(|(_, i)| i).collect()
}

/// A kind on the GPU.
struct GpuKind {
    /// The terrain whose scatter placed its trees (a scene may hold
    /// several, #1888): what a rebake of that terrain replaces.
    owner: flint_core::EntityId,
    model: String,
    count: u32,
    /// Into the sun's cascades: not a far ring's (#1944).
    casts: bool,
    tiles: Vec<Tile>,
    /// This camera's tiles, nearest first.
    order: Vec<u32>,
    bind: wgpu::BindGroup,
    // Kept alive for the bind group, and counted (`texture_bytes`)
    textures: [wgpu::Texture; 2],
    _buffers: [CountedBuffer; 2],
    /// The cull's (#1935): each tile's share of `visible` from its first
    /// entry, the group the draws read it through (a tile's share at its
    /// offset), the tiles' indirect draws, and the cull's group 0.
    first: Vec<u32>,
    visible: wgpu::BindGroup,
    args: CountedBuffer,
    cull: wgpu::BindGroup,
    _visible: [CountedBuffer; 2],
    /// Its forest tiles (#1936): each card tile's canopy centre (`None`:
    /// no canopy there), and the canopies themselves.
    tile_canopy: Vec<Option<[f32; 3]>>,
    canopy: Option<GpuCanopy>,
    _centres: CountedBuffer,
}

/// A tile's indirect draw's bytes (wgpu's `DrawIndirectArgs`).
const ARGS: u64 = 16;

/// The scene, shadow, cull and pyramid pipelines and their own layouts.
pub struct ImpostorPipelines {
    /// The cards tested and lit in one draw (the pre-pass off).
    scene: wgpu::RenderPipeline,
    /// The pre-pass: depth alone (#1935).
    depth: wgpu::RenderPipeline,
    /// Lit at `Equal` after the pre-pass, the first card lit keeping a
    /// pixel (#1935).
    lit: wgpu::RenderPipeline,
    shadow: wgpu::RenderPipeline,
    /// The canopies (#1936): lit, and into the farthest cascade.
    canopy: wgpu::RenderPipeline,
    canopy_shadow: wgpu::RenderPipeline,
    /// A workgroup a tile, a thread a tree (#1935).
    cull: wgpu::ComputePipeline,
    /// The pyramid's first level from the scene's depth, and each next one.
    first: wgpu::ComputePipeline,
    down: wgpu::ComputePipeline,
    kind_layout: wgpu::BindGroupLayout,
    /// Group 3 of the scene draws: the cull's list at a tile's offset.
    visible_layout: wgpu::BindGroupLayout,
    cull_kind_layout: wgpu::BindGroupLayout,
    cull_view_layout: wgpu::BindGroupLayout,
    first_layout: wgpu::BindGroupLayout,
    down_layout: wgpu::BindGroupLayout,
}

impl ImpostorPipelines {
    fn new(
        device: &wgpu::Device,
        format: wgpu::TextureFormat,
        samples: u32,
        layouts: &FeatureLayouts<'_>,
    ) -> Self {
        let shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Impostor Shader"),
            source: wgpu::ShaderSource::Wgsl(source().into()),
        });
        let texture = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: true },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let uniform = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX | wgpu::ShaderStages::FRAGMENT,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Uniform,
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let vertex_storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: wgpu::ShaderStages::VERTEX,
            ty: wgpu::BindingType::Buffer {
                ty: wgpu::BufferBindingType::Storage { read_only: true },
                has_dynamic_offset: false,
                min_binding_size: None,
            },
            count: None,
        };
        let kind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Kind Layout"),
            entries: &[
                uniform(0),
                texture(1),
                texture(2),
                wgpu::BindGroupLayoutEntry {
                    binding: 3,
                    visibility: wgpu::ShaderStages::FRAGMENT,
                    ty: wgpu::BindingType::Sampler(wgpu::SamplerBindingType::Filtering),
                    count: None,
                },
                wgpu::BindGroupLayoutEntry {
                    binding: 4,
                    visibility: wgpu::ShaderStages::VERTEX,
                    ty: wgpu::BindingType::Buffer {
                        ty: wgpu::BufferBindingType::Storage { read_only: true },
                        has_dynamic_offset: false,
                        min_binding_size: None,
                    },
                    count: None,
                },
                uniform(5),
                // The canopy (#1936): tile centres, vertices, look
                vertex_storage(6),
                vertex_storage(7),
                uniform(8),
            ],
        });
        let buffer = |binding, visibility, ty, dynamic| wgpu::BindGroupLayoutEntry {
            binding,
            visibility,
            ty: wgpu::BindingType::Buffer {
                ty,
                has_dynamic_offset: dynamic,
                min_binding_size: None,
            },
            count: None,
        };
        let read = wgpu::BufferBindingType::Storage { read_only: true };
        let write = wgpu::BufferBindingType::Storage { read_only: false };
        let compute = wgpu::ShaderStages::COMPUTE;
        // The cull's list, at a tile's share
        let visible_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Visible Layout"),
            entries: &[buffer(0, wgpu::ShaderStages::VERTEX, read, true)],
        });
        let scene_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Impostor Pipeline Layout"),
            bind_group_layouts: &[
                Some(layouts.transform),
                Some(&kind_layout),
                Some(layouts.lights),
                Some(&visible_layout),
            ],
            immediate_size: 0,
        });
        let shadow_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Impostor Shadow Pipeline Layout"),
            bind_group_layouts: &[Some(layouts.transform), Some(&kind_layout)],
            immediate_size: 0,
        });
        let primitive = wgpu::PrimitiveState {
            topology: wgpu::PrimitiveTopology::TriangleList,
            strip_index_format: None,
            front_face: wgpu::FrontFace::Ccw,
            // A card always faces its eye; neither side is culled
            cull_mode: None,
            polygon_mode: wgpu::PolygonMode::Fill,
            unclipped_depth: false,
            conservative: false,
        };
        // The camera's draws: one vertex stage, three ways to finish
        let camera = |label, fragment, blend, writes, depth| {
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some(label),
                layout: Some(&scene_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_impostor"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some(fragment),
                    targets: &[Some(wgpu::ColorTargetState {
                        format,
                        blend,
                        write_mask: writes,
                    })],
                    compilation_options: Default::default(),
                }),
                primitive,
                depth_stencil: Some(depth),
                multisample: wgpu::MultisampleState {
                    count: samples,
                    ..Default::default()
                },
                multiview_mask: None,
                cache: None,
            })
        };
        let scene = camera(
            "Impostor Pipeline",
            "fs_impostor",
            None,
            wgpu::ColorWrites::ALL,
            targets::depth(true),
        );
        // The pre-pass writes alpha 0 where a card wins the depth test
        // (#1935), and the lit draw lays its colour only where alpha is 0,
        // setting it back to 1. At `Equal` every card tied with the depth
        // passes, and a tie with what drew before the cards (the ground, a
        // mesh) too; this way the first card lit wins a tie and the ground
        // keeps its own, as the depth test's `Less` decided in one draw.
        let depth = camera(
            "Impostor Depth Pipeline",
            "fs_impostor_depth",
            None,
            wgpu::ColorWrites::ALPHA,
            targets::depth(true),
        );
        let first_wins = wgpu::BlendComponent {
            src_factor: wgpu::BlendFactor::OneMinusDstAlpha,
            dst_factor: wgpu::BlendFactor::DstAlpha,
            operation: wgpu::BlendOperation::Add,
        };
        let lit = camera(
            "Impostor Lit Pipeline",
            "fs_impostor",
            Some(wgpu::BlendState {
                color: first_wins,
                alpha: first_wins,
            }),
            wgpu::ColorWrites::ALL,
            wgpu::DepthStencilState {
                depth_write_enabled: Some(false),
                depth_compare: Some(wgpu::CompareFunction::Equal),
                ..targets::depth(false)
            },
        );
        let shadow = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Impostor Shadow Pipeline"),
            layout: Some(&shadow_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_impostor_shadow"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_impostor_shadow"),
                targets: &[],
                compilation_options: Default::default(),
            }),
            primitive,
            // The shadow casters' depth state (flint-render's shadow.rs)
            depth_stencil: Some(wgpu::DepthStencilState {
                format: wgpu::TextureFormat::Depth32Float,
                depth_write_enabled: Some(true),
                depth_compare: Some(wgpu::CompareFunction::Less),
                stencil: wgpu::StencilState::default(),
                bias: wgpu::DepthBiasState {
                    constant: 2,
                    slope_scale: 2.0,
                    clamp: 0.0,
                },
            }),
            multisample: wgpu::MultisampleState::default(),
            multiview_mask: None,
            cache: None,
        });

        // The canopies (#1936): an instance a tile, drawn before the cards
        // with depth as any opaque thing, and into the farthest cascade
        let canopy_layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
            label: Some("Impostor Canopy Pipeline Layout"),
            bind_group_layouts: &[
                Some(layouts.transform),
                Some(&kind_layout),
                Some(layouts.lights),
            ],
            immediate_size: 0,
        });
        let canopy = device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
            label: Some("Impostor Canopy Pipeline"),
            layout: Some(&canopy_layout),
            vertex: wgpu::VertexState {
                module: &shader,
                entry_point: Some("vs_canopy"),
                buffers: &[],
                compilation_options: Default::default(),
            },
            fragment: Some(wgpu::FragmentState {
                module: &shader,
                entry_point: Some("fs_canopy"),
                targets: &[Some(wgpu::ColorTargetState {
                    format,
                    blend: None,
                    write_mask: wgpu::ColorWrites::ALL,
                })],
                compilation_options: Default::default(),
            }),
            primitive,
            depth_stencil: Some(targets::depth(true)),
            multisample: wgpu::MultisampleState {
                count: samples,
                ..Default::default()
            },
            multiview_mask: None,
            cache: None,
        });
        let canopy_shadow =
            device.create_render_pipeline_counted(&wgpu::RenderPipelineDescriptor {
                label: Some("Impostor Canopy Shadow Pipeline"),
                layout: Some(&shadow_layout),
                vertex: wgpu::VertexState {
                    module: &shader,
                    entry_point: Some("vs_canopy"),
                    buffers: &[],
                    compilation_options: Default::default(),
                },
                fragment: Some(wgpu::FragmentState {
                    module: &shader,
                    entry_point: Some("fs_canopy_shadow"),
                    targets: &[],
                    compilation_options: Default::default(),
                }),
                primitive,
                depth_stencil: Some(wgpu::DepthStencilState {
                    format: wgpu::TextureFormat::Depth32Float,
                    depth_write_enabled: Some(true),
                    depth_compare: Some(wgpu::CompareFunction::Less),
                    stencil: wgpu::StencilState::default(),
                    bias: wgpu::DepthBiasState {
                        constant: 2,
                        slope_scale: 2.0,
                        clamp: 0.0,
                    },
                }),
                multisample: wgpu::MultisampleState::default(),
                multiview_mask: None,
                cache: None,
            });

        // The cull (#1935): the kind, its trees, the list, the draws, the
        // frame; then the camera's slot and the pyramid
        let cull_kind_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Cull Kind Layout"),
            entries: &[
                buffer(0, compute, wgpu::BufferBindingType::Uniform, false),
                buffer(1, compute, read, false),
                buffer(2, compute, write, false),
                buffer(3, compute, write, false),
                buffer(4, compute, wgpu::BufferBindingType::Uniform, false),
                buffer(5, compute, read, false),
                // The canopy's tile centres (#1936)
                buffer(6, compute, read, false),
            ],
        });
        let unfiltered = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::Texture {
                sample_type: wgpu::TextureSampleType::Float { filterable: false },
                view_dimension: wgpu::TextureViewDimension::D2,
                multisampled: false,
            },
            count: None,
        };
        let storage = |binding| wgpu::BindGroupLayoutEntry {
            binding,
            visibility: compute,
            ty: wgpu::BindingType::StorageTexture {
                access: wgpu::StorageTextureAccess::WriteOnly,
                format: wgpu::TextureFormat::R32Float,
                view_dimension: wgpu::TextureViewDimension::D2,
            },
            count: None,
        };
        let cull_view_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Cull View Layout"),
            entries: &[
                buffer(0, compute, wgpu::BufferBindingType::Uniform, true),
                unfiltered(1),
            ],
        });
        let first_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Hi-Z First Layout"),
            entries: &[
                wgpu::BindGroupLayoutEntry {
                    binding: 0,
                    visibility: compute,
                    ty: wgpu::BindingType::Texture {
                        sample_type: wgpu::TextureSampleType::Depth,
                        view_dimension: wgpu::TextureViewDimension::D2,
                        multisampled: false,
                    },
                    count: None,
                },
                storage(1),
            ],
        });
        let down_layout = device.create_bind_group_layout(&wgpu::BindGroupLayoutDescriptor {
            label: Some("Impostor Hi-Z Down Layout"),
            entries: &[unfiltered(2), storage(3)],
        });
        let compute_pipeline =
            |label, layouts: &[Option<&wgpu::BindGroupLayout>], module, entry| {
                let layout = device.create_pipeline_layout(&wgpu::PipelineLayoutDescriptor {
                    label: Some(label),
                    bind_group_layouts: layouts,
                    immediate_size: 0,
                });
                device.create_compute_pipeline_counted(&wgpu::ComputePipelineDescriptor {
                    label: Some(label),
                    layout: Some(&layout),
                    module,
                    entry_point: Some(entry),
                    compilation_options: Default::default(),
                    cache: None,
                })
            };
        let cull_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Impostor Cull Shader"),
            source: wgpu::ShaderSource::Wgsl(cull_source().into()),
        });
        let pyramid_shader = device.create_trusted_shader_module(wgpu::ShaderModuleDescriptor {
            label: Some("Impostor Hi-Z Shader"),
            source: wgpu::ShaderSource::Wgsl(pyramid_source().into()),
        });
        let cull = compute_pipeline(
            "Impostor Cull",
            &[Some(&cull_kind_layout), Some(&cull_view_layout)],
            &cull_shader,
            "cs_cull",
        );
        let first = compute_pipeline(
            "Impostor Hi-Z First",
            &[Some(&first_layout)],
            &pyramid_shader,
            "cs_first",
        );
        let down = compute_pipeline(
            "Impostor Hi-Z Down",
            &[Some(&down_layout)],
            &pyramid_shader,
            "cs_down",
        );
        Self {
            scene,
            depth,
            lit,
            shadow,
            canopy,
            canopy_shadow,
            cull,
            first,
            down,
            kind_layout,
            visible_layout,
            cull_kind_layout,
            cull_view_layout,
            first_layout,
            down_layout,
        }
    }
}

/// The impostors' render feature.
pub struct ImpostorFeature {
    pipelines: Option<Arc<ImpostorPipelines>>,
    /// The build failed once: an MSAA change doesn't try again.
    failed: bool,
    transform_layout: Option<wgpu::BindGroupLayout>,
    kinds: Vec<GpuKind>,
    /// The frame's eye and light, shared by every kind's group.
    frame: Option<CountedBuffer>,
    frame_now: FrameUniforms,
    /// The camera's view (group 0 of the scene draw).
    view: Option<(CountedBuffer, wgpu::BindGroup)>,
    /// Each shadow layer's view, made as layers are met.
    shadow_views: Vec<Option<(CountedBuffer, wgpu::BindGroup)>>,
    /// The cull's uniform slots (#1935), and the next one this submission
    /// takes.
    cull_slots: Option<CountedBuffer>,
    next_slot: u64,
    /// This view's depth pyramid (#1935): a comic panel's is swapped in
    /// with its view.
    pyramid: Option<DepthPyramid>,
    /// The knobs (#1935): cull by the last frame's depth, and draw the
    /// depth first.
    occlusion: bool,
    prepass: bool,
}

impl Default for ImpostorFeature {
    fn default() -> Self {
        Self {
            pipelines: None,
            failed: false,
            transform_layout: None,
            kinds: Vec::new(),
            frame: None,
            frame_now: FrameUniforms::default(),
            view: None,
            shadow_views: Vec::new(),
            cull_slots: None,
            next_slot: 0,
            pyramid: None,
            occlusion: true,
            prepass: true,
        }
    }
}

/// Its knobs (#1935), each a quality key (`impostors.occlusion`): both on.
static KNOBS: [Knob; 2] = [
    Knob {
        key: "occlusion",
        label: "Cull hidden cards",
        kind: KnobKind::Bool,
        range: (0.0, 1.0),
        quality: true,
        help: "leave out the cards the last frame's depth hid, as the GPU culls them",
    },
    Knob {
        key: "prepass",
        label: "Depth pre-pass",
        kind: KnobKind::Bool,
        range: (0.0, 1.0),
        quality: true,
        help: "draw the cards' depth first, then light each pixel once",
    },
];

impl ImpostorFeature {
    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::<ImpostorFeature>::default()
    }

    /// Whether it draws: kinds with trees or forest tiles, on a device with
    /// the pipelines.
    pub fn drawing(&self) -> bool {
        self.pipelines.is_some() && self.kinds.iter().any(|k| k.count > 0 || k.canopy.is_some())
    }

    /// How many forest tiles each kind holds (#1936), by model.
    pub fn canopy_tiles(&self) -> Vec<(String, u32)> {
        self.kinds
            .iter()
            .filter_map(|k| Some((k.model.clone(), k.canopy.as_ref()?.tiles.len() as u32)))
            .collect()
    }

    /// How many trees each kind draws, by model.
    pub fn counts(&self) -> Vec<(String, u32)> {
        self.kinds
            .iter()
            .map(|k| (k.model.clone(), k.count))
            .collect()
    }

    /// Forget every kind (the next scene).
    pub fn clear(&mut self) {
        self.kinds.clear();
    }

    /// Forget the kinds the terrain `owner` placed (its rebake), keeping
    /// every other terrain's.
    pub fn forget(&mut self, owner: flint_core::EntityId) {
        self.kinds.retain(|k| k.owner != owner);
    }

    /// Upload `kinds`, the terrain `owner`'s trees, after those already
    /// in. A device without the pipelines keeps none and says so.
    pub fn add_kinds(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        owner: flint_core::EntityId,
        kinds: Vec<ImpostorKind>,
    ) {
        let Some(pipelines) = self.pipelines.clone() else {
            if !kinds.is_empty() {
                tracing::warn!(
                    "impostors: this renderer has no impostor pipeline, so far trees aren't drawn"
                );
            }
            return;
        };
        let frame = self
            .frame
            .get_or_insert_with(|| {
                device.create_buffer_counted(&wgpu::BufferDescriptor {
                    label: Some("Impostor Frame Uniforms"),
                    size: std::mem::size_of::<FrameUniforms>() as u64,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .clone();
        for kind in kinds {
            if kind.trees.is_empty() && kind.canopy.as_ref().is_none_or(|c| c.tiles.is_empty()) {
                continue;
            }
            self.kinds
                .push(upload_kind(device, queue, &pipelines, &frame, owner, kind));
        }
    }

    /// The camera's cull (#1935), before the shadows: this view's pyramid
    /// made at the scene's size, the camera's slot written, then a
    /// workgroup a tile writing its share and its indirect draw whole.
    fn cull(&mut self, cx: &mut EncodeCx<'_>) {
        let Some(pipelines) = self.pipelines.clone() else {
            return;
        };
        let slots = self
            .cull_slots
            .get_or_insert_with(|| {
                cx.device.create_buffer_counted(&wgpu::BufferDescriptor {
                    label: Some("Impostor Cull Views"),
                    size: CULL_SLOT * CULL_SLOTS,
                    usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
                    mapped_at_creation: false,
                })
            })
            .clone();
        let size = (cx.size.0.max(1), cx.size.1.max(1));
        if self.pyramid.as_ref().is_none_or(|p| p.size != size) {
            self.pyramid = Some(DepthPyramid::new(cx.device, &pipelines, &slots, size));
        }
        let Some(pyramid) = &self.pyramid else {
            return;
        };
        let view_proj = cx.camera.view_projection_matrix();
        let eye = cx.camera.position;
        // The last frame's depth, while the eye is where it was drawn from
        let read = self.occlusion
            && pyramid.drawn.is_some_and(|(_, e)| {
                let d = [e[0] - eye.x, e[1] - eye.y, e[2] - eye.z];
                (d[0] * d[0] + d[1] * d[1] + d[2] * d[2]).sqrt() <= OCCLUSION_STEP
            });
        let u = CullView {
            last_view_proj: pyramid.drawn.map_or_else(identity, |(m, _)| m),
            planes: flint_render::Frustum::from_view_projection(&view_proj).planes,
            pyramid: [
                size.0 as f32,
                size.1 as f32,
                pyramid.levels as f32,
                read as u32 as f32,
            ],
        };
        let offset = (self.next_slot % CULL_SLOTS) * CULL_SLOT;
        self.next_slot += 1;
        cx.queue
            .write_buffer_counted(&slots, offset, bytemuck::bytes_of(&u));
        let mut pass = cx.encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
            label: Some("Impostor Cull"),
            timestamp_writes: None,
        });
        pass.set_pipeline(&pipelines.cull);
        pass.set_bind_group(1, &pyramid.cull, &[offset as u32]);
        for kind in &self.kinds {
            // A workgroup a tile, in rows of at most the dispatch's limit
            let n = kind.tiles.len() as u32;
            let (x, y) = (n.min(MAX_GROUPS), n.div_ceil(MAX_GROUPS));
            pass.set_bind_group(0, &kind.cull, &[]);
            pass.dispatch_workgroups(x, y, 1);
        }
    }

    /// After the scene (#1935): this view's pyramid from the scene's depth,
    /// and the camera that drew it.
    fn build_pyramid(&mut self, cx: &mut EncodeCx<'_>) {
        let (Some(pipelines), Some(depth)) = (self.pipelines.clone(), cx.depth) else {
            return;
        };
        let size = (cx.size.0.max(1), cx.size.1.max(1));
        // Made at this size by the cull before the shadows
        let Some(pyramid) = self.pyramid.as_mut().filter(|p| p.size == size) else {
            return;
        };
        if pyramid.first.as_ref().is_none_or(|(v, _)| v != depth) {
            let group = cx
                .device
                .create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Impostor Hi-Z First"),
                    layout: &pipelines.first_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 0,
                            resource: wgpu::BindingResource::TextureView(depth),
                        },
                        wgpu::BindGroupEntry {
                            binding: 1,
                            resource: wgpu::BindingResource::TextureView(&pyramid.first_level),
                        },
                    ],
                });
            pyramid.first = Some((depth.clone(), group));
        }
        let Some((_, first)) = &pyramid.first else {
            return;
        };
        let groups = |level: u32| {
            let (w, h) = pyramid.level_size(level);
            (w.div_ceil(PYRAMID_GROUP), h.div_ceil(PYRAMID_GROUP))
        };
        {
            let mut pass = cx.encoder.begin_compute_pass(&wgpu::ComputePassDescriptor {
                label: Some("Impostor Hi-Z"),
                timestamp_writes: None,
            });
            pass.set_pipeline(&pipelines.first);
            pass.set_bind_group(0, first, &[]);
            let (x, y) = groups(0);
            pass.dispatch_workgroups(x, y, 1);
            pass.set_pipeline(&pipelines.down);
            for (l, group) in pyramid.down.iter().enumerate() {
                pass.set_bind_group(0, group, &[]);
                let (x, y) = groups(l as u32 + 1);
                pass.dispatch_workgroups(x, y, 1);
            }
        }
        let p = cx.camera.position;
        pyramid.drawn = Some((cx.camera.view_projection_matrix(), [p.x, p.y, p.z]));
    }

    /// The scene pass's draws in order, each a draw a kind (#1935): with
    /// the pre-pass every kind's depth, then every kind lit; else every
    /// kind tested and lit at once. What each is called and its pipeline's
    /// name.
    fn passes(&self) -> &'static [(&'static str, &'static str)] {
        if self.prepass {
            &[(DEPTH_LABEL, "impostors depth"), (LABEL, "impostors lit")]
        } else {
            &[(LABEL, NAME)]
        }
    }

    /// The core's transform layout's group over a buffer of its own.
    fn view_group(
        &self,
        device: &wgpu::Device,
        label: &str,
    ) -> Option<(CountedBuffer, wgpu::BindGroup)> {
        let layout = self.transform_layout.as_ref()?;
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some(label),
            size: std::mem::size_of::<TransformUniforms>() as u64,
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some(label),
            layout,
            entries: &[wgpu::BindGroupEntry {
                binding: 0,
                resource: buffer.as_entire_binding(),
            }],
        });
        Some((buffer, bind))
    }
}

impl DepthPyramid {
    /// Level 0's size: half the depth's, rounded down, at least a texel.
    fn base(size: (u32, u32)) -> (u32, u32) {
        ((size.0 / 2).max(1), (size.1 / 2).max(1))
    }

    /// Level `l`'s size (a texture's mips: halved, rounded down).
    fn level_size(&self, l: u32) -> (u32, u32) {
        let (w, h) = Self::base(self.size);
        ((w >> l).max(1), (h >> l).max(1))
    }

    /// The pyramid of a depth of `size`, holding no depth yet.
    fn new(
        device: &wgpu::Device,
        pipelines: &ImpostorPipelines,
        slots: &wgpu::Buffer,
        size: (u32, u32),
    ) -> Self {
        let (w, h) = Self::base(size);
        let levels = 32 - w.max(h).leading_zeros();
        let texture = device.create_texture_counted(&wgpu::TextureDescriptor {
            label: Some("Impostor Hi-Z"),
            size: wgpu::Extent3d {
                width: w,
                height: h,
                depth_or_array_layers: 1,
            },
            mip_level_count: levels,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format: wgpu::TextureFormat::R32Float,
            usage: wgpu::TextureUsages::STORAGE_BINDING | wgpu::TextureUsages::TEXTURE_BINDING,
            view_formats: &[],
        });
        let level = |l: u32| {
            texture.create_view(&wgpu::TextureViewDescriptor {
                label: Some("Impostor Hi-Z Level"),
                base_mip_level: l,
                mip_level_count: Some(1),
                ..Default::default()
            })
        };
        let down = (1..levels)
            .map(|l| {
                device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
                    label: Some("Impostor Hi-Z Down"),
                    layout: &pipelines.down_layout,
                    entries: &[
                        wgpu::BindGroupEntry {
                            binding: 2,
                            resource: wgpu::BindingResource::TextureView(&level(l - 1)),
                        },
                        wgpu::BindGroupEntry {
                            binding: 3,
                            resource: wgpu::BindingResource::TextureView(&level(l)),
                        },
                    ],
                })
            })
            .collect();
        let cull = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            label: Some("Impostor Cull View"),
            layout: &pipelines.cull_view_layout,
            entries: &[
                wgpu::BindGroupEntry {
                    binding: 0,
                    resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                        buffer: slots,
                        offset: 0,
                        size: wgpu::BufferSize::new(std::mem::size_of::<CullView>() as u64),
                    }),
                },
                wgpu::BindGroupEntry {
                    binding: 1,
                    resource: wgpu::BindingResource::TextureView(
                        &texture.create_view(&Default::default()),
                    ),
                },
            ],
        });
        Self {
            size,
            levels,
            first: None,
            first_level: level(0),
            down,
            cull,
            drawn: None,
            texture,
        }
    }
}

/// A kind's atlas, uniforms and trees on the GPU, in one group.
fn upload_kind(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    pipelines: &ImpostorPipelines,
    frame: &wgpu::Buffer,
    owner: flint_core::EntityId,
    mut kind: ImpostorKind,
) -> GpuKind {
    let shape = kind.atlas.images.shape;
    let reach = shape.radius + shape.center[0].abs().max(shape.center[2].abs());
    let side = if kind.far { FAR_TILE } else { TILE };
    let tiles = tile_by(&mut kind.trees, reach, shape.center[1], side);
    // Each card tile's canopy (#1936), by the square's key: its index,
    // written into each of its trees and its share, and its centre
    let canopy_index: std::collections::HashMap<(i64, i64), u32> = kind
        .canopy
        .iter()
        .flat_map(|c| c.tiles.iter().enumerate())
        .map(|(i, t)| (t.key, i as u32))
        .collect();
    let mut tile_canopy = Vec::with_capacity(tiles.len());
    let mut tile_index = Vec::with_capacity(tiles.len());
    for t in &tiles {
        let first = &kind.trees[t.range.start as usize];
        let key = (
            (first.base[2] / side).floor() as i64,
            (first.base[0] / side).floor() as i64,
        );
        let index = canopy_index.get(&key).copied();
        let centre = index.and_then(|i| {
            let c = kind.canopy.as_ref()?;
            Some(c.tiles[i as usize].centre)
        });
        for tree in &mut kind.trees[t.range.start as usize..t.range.end as usize] {
            tree.thin[2] = index.map_or(-1.0, |i| i as f32);
        }
        tile_canopy.push(centre);
        tile_index.push(index.unwrap_or(u32::MAX));
    }
    // Each tile's share of the cull's list starts where a draw can bind it
    // (#1935): at a multiple of the storage offset alignment
    let align = device.limits().min_storage_buffer_offset_alignment / 4;
    let (first, len, widest) = tile_shares(&tiles, align);
    let shares: Vec<[u32; 4]> = tiles
        .iter()
        .zip(&first)
        .zip(&tile_index)
        .map(|((t, &f), &c)| [t.range.start, t.range.end, f, c])
        .collect();
    let band = kind.canopy.as_ref().map_or([0.0; 2], |c| c.band);
    let canopy = upload_canopy(device, queue, kind.canopy.as_ref());
    let size = wgpu::Extent3d {
        width: shape.size(),
        height: shape.size(),
        depth_or_array_layers: 1,
    };
    let atlas = |label: &str, format, bytes: &[u8]| {
        device.create_texture_with_data_counted(
            queue,
            &wgpu::TextureDescriptor {
                label: Some(label),
                size,
                mip_level_count: shape.levels(),
                sample_count: 1,
                dimension: wgpu::TextureDimension::D2,
                format,
                usage: wgpu::TextureUsages::TEXTURE_BINDING | wgpu::TextureUsages::COPY_DST,
                view_formats: &[],
            },
            wgpu::util::TextureDataOrder::LayerMajor,
            bytes,
        )
    };
    let albedo = atlas(
        "Impostor Albedo Atlas",
        wgpu::TextureFormat::Rgba8UnormSrgb,
        &kind.atlas.images.albedo,
    );
    let normal = atlas(
        "Impostor Normal Atlas",
        wgpu::TextureFormat::Rgba8Unorm,
        &kind.atlas.images.normal,
    );
    let sampler = device.create_sampler(&wgpu::SamplerDescriptor {
        label: Some("Impostor Sampler"),
        address_mode_u: wgpu::AddressMode::ClampToEdge,
        address_mode_v: wgpu::AddressMode::ClampToEdge,
        mag_filter: wgpu::FilterMode::Linear,
        min_filter: wgpu::FilterMode::Linear,
        mipmap_filter: wgpu::MipmapFilterMode::Linear,
        ..Default::default()
    });
    let uniforms = KindUniforms {
        center: [
            shape.center[0],
            shape.center[1],
            shape.center[2],
            shape.radius,
        ],
        params: [
            shape.frames as f32,
            kind.atlas.metallic,
            kind.atlas.roughness,
            band[0],
        ],
        extent: [
            shape.half_extent[0],
            shape.half_extent[1],
            shape.half_extent[2],
            band[1],
        ],
    };
    let kind_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Kind Uniforms"),
        size: std::mem::size_of::<KindUniforms>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer_counted(&kind_buffer, 0, bytemuck::bytes_of(&uniforms));
    // A kind of forest tiles alone (a far ring's past its cards) has no
    // tree: its buffer holds one, never read
    let trees = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Trees"),
        size: (std::mem::size_of::<ImpostorInstance>() * kind.trees.len().max(1)) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let share_buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Tile Shares"),
        size: (16 * shares.len().max(1)) as u64,
        usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    queue.write_buffer_counted(&share_buffer, 0, bytemuck::cast_slice(&shares));
    let visible = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Visible"),
        size: 4 * len as u64,
        usage: wgpu::BufferUsages::STORAGE,
        mapped_at_creation: false,
    });
    let args = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Tile Draws"),
        size: ARGS * tiles.len().max(1) as u64,
        usage: wgpu::BufferUsages::STORAGE
            | wgpu::BufferUsages::INDIRECT
            | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let visible_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
        label: Some("Impostor Visible"),
        layout: &pipelines.visible_layout,
        entries: &[wgpu::BindGroupEntry {
            binding: 0,
            resource: wgpu::BindingResource::Buffer(wgpu::BufferBinding {
                buffer: &visible,
                offset: 0,
                size: wgpu::BufferSize::new(4 * widest as u64),
            }),
        }],
    });
    let cull = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
        label: Some("Impostor Cull Kind"),
        layout: &pipelines.cull_kind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: kind_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: trees.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: visible.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: args.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: share_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: canopy.centres.as_entire_binding(),
            },
        ],
    });
    queue.write_buffer_counted(&trees, 0, bytemuck::cast_slice(&kind.trees));
    let albedo_view = albedo.create_view(&Default::default());
    let normal_view = normal.create_view(&Default::default());
    let bind = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
        label: Some("Impostor Kind"),
        layout: &pipelines.kind_layout,
        entries: &[
            wgpu::BindGroupEntry {
                binding: 0,
                resource: kind_buffer.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 1,
                resource: wgpu::BindingResource::TextureView(&albedo_view),
            },
            wgpu::BindGroupEntry {
                binding: 2,
                resource: wgpu::BindingResource::TextureView(&normal_view),
            },
            wgpu::BindGroupEntry {
                binding: 3,
                resource: wgpu::BindingResource::Sampler(&sampler),
            },
            wgpu::BindGroupEntry {
                binding: 4,
                resource: trees.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 5,
                resource: frame.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 6,
                resource: canopy.centres.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 7,
                resource: canopy.vertices.as_entire_binding(),
            },
            wgpu::BindGroupEntry {
                binding: 8,
                resource: canopy.look.as_entire_binding(),
            },
        ],
    });
    let UploadedCanopy {
        centres,
        vertices,
        look,
        indices,
    } = canopy;
    let canopy = match (kind.canopy, indices) {
        (Some(c), Some((indices, index_count))) if !c.tiles.is_empty() => Some(GpuCanopy {
            band: c.band,
            tiles: c.tiles.iter().map(|t| (t.centre, t.min, t.max)).collect(),
            runs: Vec::new(),
            indices,
            index_count,
            _buffers: [vertices, look],
        }),
        _ => None,
    };
    GpuKind {
        owner,
        model: kind.model,
        count: kind.trees.len() as u32,
        casts: !kind.far,
        tiles,
        order: Vec::new(),
        bind,
        textures: [albedo, normal],
        _buffers: [kind_buffer, trees],
        first,
        visible: visible_group,
        args,
        cull,
        _visible: [visible, share_buffer],
        tile_canopy,
        canopy,
        _centres: centres,
    }
}

/// A kind's canopy buffers (#1936): every tile's centre, its vertices and
/// look, and the one tile's lattice as triangles with their count; each
/// a stand-in a vertex or a uniform long for a kind with none.
struct UploadedCanopy {
    centres: CountedBuffer,
    vertices: CountedBuffer,
    look: CountedBuffer,
    indices: Option<(CountedBuffer, u32)>,
}

fn upload_canopy(
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    canopy: Option<&KindCanopy>,
) -> UploadedCanopy {
    let storage = |label, data: &[[f32; 4]]| {
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some(label),
            size: (16 * data.len().max(1)) as u64,
            usage: wgpu::BufferUsages::STORAGE | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        if !data.is_empty() {
            queue.write_buffer_counted(&buffer, 0, bytemuck::cast_slice(data));
        }
        buffer
    };
    let tiles = canopy.map_or(&[][..], |c| &c.tiles[..]);
    let centres: Vec<[f32; 4]> = tiles
        .iter()
        .map(|t| [t.centre[0], t.centre[1], t.centre[2], 0.0])
        .collect();
    let vertices: Vec<[f32; 4]> = tiles
        .iter()
        .flat_map(|t| t.vertices.iter())
        .flat_map(|v| [[v[0], v[1], v[2], v[3]], [v[4], v[5], v[6], v[7]]])
        .collect();
    let look = device.create_buffer_counted(&wgpu::BufferDescriptor {
        label: Some("Impostor Canopy Look"),
        size: std::mem::size_of::<canopy::CanopyLook>() as u64,
        usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        mapped_at_creation: false,
    });
    let zero = canopy::CanopyLook {
        bins: [[0.0; 4]; canopy::ELEVATIONS * 3],
        misc: [1.0, 0.0, 0.0, 1.0],
        crowns: [0.0; 4],
    };
    queue.write_buffer_counted(
        &look,
        0,
        bytemuck::bytes_of(canopy.map_or(&zero, |c| &c.look)),
    );
    let indices = (!tiles.is_empty()).then(|| {
        let lattice = canopy::lattice_indices();
        let buffer = device.create_buffer_counted(&wgpu::BufferDescriptor {
            label: Some("Impostor Canopy Lattice"),
            size: (4 * lattice.len()) as u64,
            usage: wgpu::BufferUsages::INDEX | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        });
        queue.write_buffer_counted(&buffer, 0, bytemuck::cast_slice(&lattice));
        (buffer, lattice.len() as u32)
    });
    UploadedCanopy {
        centres: storage("Impostor Canopy Tiles", &centres),
        vertices: storage("Impostor Canopy Vertices", &vertices),
        look,
        indices,
    }
}

/// Toward the light a shadow view looks from: its depth axis (the third
/// row of an orthographic view-projection) turned round.
pub fn toward_light(view_proj: &[[f32; 4]; 4]) -> [f32; 3] {
    let row = [-view_proj[0][2], -view_proj[1][2], -view_proj[2][2]];
    let l = (row[0] * row[0] + row[1] * row[1] + row[2] * row[2]).sqrt();
    if l > 0.0 {
        row.map(|c| c / l)
    } else {
        [0.0, 1.0, 0.0]
    }
}

fn identity() -> [[f32; 4]; 4] {
    [
        [1.0, 0.0, 0.0, 0.0],
        [0.0, 1.0, 0.0, 0.0],
        [0.0, 0.0, 1.0, 0.0],
        [0.0, 0.0, 0.0, 1.0],
    ]
}

fn view_uniforms(view_proj: [[f32; 4]; 4], camera_pos: [f32; 3]) -> TransformUniforms {
    TransformUniforms {
        view_proj,
        model: identity(),
        model_inv_transpose: identity(),
        camera_pos,
        _pad: 0.0,
    }
}

impl RenderFeature for ImpostorFeature {
    fn name(&self) -> &'static str {
        NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &[]
    }

    fn places(&self) -> &'static [PlaceAt] {
        &PLACES
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        self.transform_layout = Some(cx.layouts.transform.clone());
        if self.failed {
            return;
        }
        let (device, format, samples, layouts) = (cx.device, cx.format, cx.samples, &cx.layouts);
        let built = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            flint_render::pipeline_cache::shared(device, "scene: impostors", cx.cache_key(), || {
                ImpostorPipelines::new(device, format, samples, layouts)
            })
        }));
        match built {
            Ok(p) => self.pipelines = Some(p),
            Err(_) => {
                tracing::warn!("Impostor pipeline creation failed: far trees aren't drawn");
                self.failed = true;
                self.pipelines = None;
            }
        }
    }

    /// A view's own depth pyramid (#1935): a comic panel culls by the
    /// depth its own camera drew.
    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        Some(Box::new(None::<DepthPyramid>))
    }

    fn swap_view(&mut self, view: &mut Box<dyn std::any::Any + Send>) {
        if let Some(theirs) = view.downcast_mut::<Option<DepthPyramid>>() {
            std::mem::swap(&mut self.pyramid, theirs);
        }
    }

    /// The last scene's trees go; the terrain's bind adds this scene's. The
    /// depth the last frame drew was the last scene's.
    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        self.clear();
        if let Some(p) = &mut self.pyramid {
            p.drawn = None;
        }
    }

    fn prepare(&mut self, _: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {}

    /// The camera's view and eye.
    fn camera(&mut self, cx: &CameraCx<'_>) {
        if !self.drawing() {
            return;
        }
        if self.view.is_none() {
            self.view = self.view_group(cx.device, "Impostor View Uniforms");
        }
        if let Some((buffer, _)) = &self.view {
            let u = view_uniforms(cx.view_proj, cx.camera_pos);
            cx.queue
                .write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[u]));
        }
        let p = cx.camera_pos;
        self.frame_now.eye = [p[0], p[1], p[2], (cx.tonemapping == 1) as u32 as f32];
        self.frame_now.light[3] = cx.draw_scale;
        let frustum = flint_render::Frustum::from_view_projection(&cx.view_proj);
        for kind in &mut self.kinds {
            kind.order = tiles_in_order(&kind.tiles, cx.camera_pos, &frustum, cx.draw_scale);
            // A tile its canopy has wholly taken over draws no card (#1936)
            if let Some(c) = &mut kind.canopy {
                let (band, eye, scale) = (c.band, cx.camera_pos, cx.draw_scale);
                kind.order
                    .retain(|&t| !past_canopy(kind.tile_canopy[t as usize], band, eye, scale));
                c.runs = canopy_runs(&c.tiles, band, eye, &frustum, scale);
            }
        }
        if let Some(frame) = &self.frame {
            cx.queue
                .write_buffer_counted(frame, 0, bytemuck::bytes_of(&self.frame_now));
        }
    }

    /// Before the shadows: a view for each shadow layer the cards may cast
    /// into (made once), and the frame's eye and the sun's direction, which
    /// every draw this frame reads from the one buffer (`camera` writes it
    /// again with the tonemapping flag; the values are the same); then the
    /// camera's cull (#1935). After the scene: the depth pyramid.
    fn encode(&mut self, place: Place, cx: &mut EncodeCx<'_>) {
        if !self.drawing() {
            return;
        }
        if place == Place::AfterScene {
            self.build_pyramid(cx);
            return;
        }
        if place != Place::BeforeShadows {
            return;
        }
        while self.shadow_views.len() < SHADOW_VIEWS {
            let group = self.view_group(cx.device, "Impostor Shadow View Uniforms");
            self.shadow_views.push(group);
        }
        let p = cx.camera.position;
        self.frame_now.eye[..3].copy_from_slice(&[p.x, p.y, p.z]);
        if let Some(l) = cx.sun_shadows {
            self.frame_now.light[..3].copy_from_slice(&l);
        }
        if let Some(frame) = &self.frame {
            cx.queue
                .write_buffer_counted(frame, 0, bytemuck::bytes_of(&self.frame_now));
        }
        self.cull(cx);
    }

    fn records(&self, place: Place) -> Records {
        if !self.drawing() {
            return Records::Idle("no impostors in the scene");
        }
        match place {
            // Two writes of one uniform are the same work as one, and the
            // cull counts into its draws: once
            Place::BeforeShadows => Records::Once("writes the frame's eye and sun and culls once"),
            _ => Records::Yes,
        }
    }

    /// Into each of the sun's cascades: a card casts only past its band's
    /// start, and the cascade's own box clips the rest.
    fn casts_into(&self, _layer: usize, from: Option<f32>) -> bool {
        self.drawing() && from.is_some()
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    fn draws_at(&self, _: Place) -> bool {
        self.drawing()
    }

    /// The depth pyramid (#1935).
    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        self.pyramid
            .iter()
            .map(|p| ("impostor_hiz", p.texture.clone()))
            .collect()
    }

    /// Each kind's atlas, albedo and normals (#1924).
    fn texture_bytes(&self) -> u64 {
        self.kinds
            .iter()
            .flat_map(|k| &k.textures)
            .map(flint_render::gpu_counts::bytes_of)
            .sum()
    }

    fn entity_components(&self) -> &'static [&'static str] {
        &[]
    }

    fn entity(
        &mut self,
        _: &mut EntityCx<'_>,
        _: &FlintWorld,
        _: flint_core::EntityId,
        _: [[f32; 4]; 4],
    ) -> bool {
        false
    }

    /// A draw a kind (its tiles' indirect draws), of every tree it holds:
    /// what the cull kept is the GPU's count, which the CPU doesn't read.
    /// With the pre-pass, each kind's depth first, then each kind lit.
    fn listed(&self, place: Place, list: &mut dyn FnMut(Listed)) -> bool {
        if !matches!(place, Place::Scene(_)) {
            return false;
        }
        if self.drawing() {
            // The canopies first (#1936): a draw a kind, an instance a tile
            for kind in &self.kinds {
                if let Some(c) = &kind.canopy {
                    let tiles = c.tiles.len() as u32;
                    list(Listed {
                        what: CANOPY_LABEL,
                        pipeline: "impostors canopy",
                        instances: tiles,
                        triangles: tiles * c.index_count / 3,
                    });
                }
            }
            for &(what, pipeline) in self.passes() {
                for kind in &self.kinds {
                    list(Listed {
                        what,
                        pipeline,
                        instances: kind.count,
                        triangles: kind.count * 2,
                    });
                }
            }
        }
        true
    }

    fn draw(&self, place: Place, cx: &mut PassCx<'_, '_>) {
        let Some(pipelines) = &self.pipelines else {
            return;
        };
        match place {
            Place::InShadows => {
                let Some(layer) = cx.shadow_layer else {
                    return;
                };
                let Some(Some((buffer, bind))) = self.shadow_views.get(layer) else {
                    return;
                };
                // The layer's view, in its own buffer (the eye and the sun
                // are the frame's, written before the shadows)
                if let Some(queue) = cx.queue {
                    let u = view_uniforms(cx.view_proj, [0.0; 3]);
                    queue.write_buffer_counted(buffer, 0, bytemuck::cast_slice(&[u]));
                }
                // The tiles in the cascade's own view (#1935), from the
                // camera's eye, where the cards fold
                let frustum = flint_render::Frustum::from_view_projection(&cx.view_proj);
                let [x, y, z, _] = self.frame_now.eye;
                let scale = self.frame_now.light[3];
                let pass = &mut *cx.pass;
                pass.set_pipeline(&pipelines.shadow);
                pass.set_bind_group(0, bind, &[]);
                for kind in self.kinds.iter().filter(|k| k.casts) {
                    pass.set_bind_group(1, &kind.bind, &[]);
                    shadow_runs(&kind.tiles, [x, y, z], &frustum, scale, |run| {
                        pass.draw(0..6, run)
                    });
                }
                // The canopies cast into the farthest cascade alone (#1936):
                // the tiles past the band's start in the cascade's view
                if layer == FARTHEST_CASCADE {
                    pass.set_pipeline(&pipelines.canopy_shadow);
                    for kind in self.kinds.iter().filter(|k| k.casts) {
                        let Some(c) = &kind.canopy else {
                            continue;
                        };
                        pass.set_bind_group(1, &kind.bind, &[]);
                        pass.set_index_buffer(c.indices.slice(..), wgpu::IndexFormat::Uint32);
                        for run in canopy_runs(&c.tiles, c.band, [x, y, z], &frustum, scale) {
                            pass.draw_indexed(0..c.index_count, 0, run);
                        }
                    }
                }
            }
            Place::Scene(_) => {
                let Some((_, view)) = &self.view else {
                    return;
                };
                let lights = cx.lights;
                let mut listed = 0;
                // The canopies first (#1936), as `listed` lists them
                let Some(canopy) = cx.pipeline(&pipelines.canopy) else {
                    return;
                };
                for kind in &self.kinds {
                    let Some(c) = &kind.canopy else {
                        continue;
                    };
                    if listed >= cx.listed_limit {
                        return;
                    }
                    listed += 1;
                    cx.timed(|pass| {
                        pass.set_pipeline(&canopy);
                        pass.set_bind_group(0, view, &[]);
                        pass.set_bind_group(1, &kind.bind, &[]);
                        pass.set_bind_group(2, lights, &[]);
                        pass.set_index_buffer(c.indices.slice(..), wgpu::IndexFormat::Uint32);
                        for run in &c.runs {
                            pass.draw_indexed(0..c.index_count, 0, run.clone());
                        }
                    });
                }
                for &(what, _) in self.passes() {
                    let pipeline = match what {
                        DEPTH_LABEL => &pipelines.depth,
                        _ if self.prepass => &pipelines.lit,
                        _ => &pipelines.scene,
                    };
                    // Its twin in a replay's overdraw view (#1817)
                    let Some(pipeline) = cx.pipeline(pipeline) else {
                        return;
                    };
                    for kind in &self.kinds {
                        if listed >= cx.listed_limit {
                            return;
                        }
                        listed += 1;
                        cx.timed(|pass| {
                            pass.set_pipeline(&pipeline);
                            pass.set_bind_group(0, view, &[]);
                            pass.set_bind_group(1, &kind.bind, &[]);
                            pass.set_bind_group(2, lights, &[]);
                            // Nearest first, so the depth test turns hidden
                            // cards away before they shade; each tile only
                            // the trees the cull kept
                            for &t in &kind.order {
                                pass.set_bind_group(
                                    3,
                                    &kind.visible,
                                    &[4 * kind.first[t as usize]],
                                );
                                pass.draw_indirect(&kind.args, ARGS * t as u64);
                            }
                        });
                    }
                }
            }
            Place::BeforeShadows | Place::AfterScene | Place::OverFrame | Place::Grab => {}
        }
    }

    fn draw_items(&self, _: PassKind, _: &mut PassCx<'_, '_>, _: &[&FeatureDraw]) {}

    /// The next submission's cameras take the cull's slots from the first.
    fn submitted(&mut self) {
        self.next_slot = 0;
    }

    fn capture(&self, _: &mut CaptureCx<'_>) -> Option<serde_json::Value> {
        None
    }

    fn restore(
        &mut self,
        _: &mut RestoreCx<'_>,
        _: RestoreSection<'_>,
        _: &InputFiles,
    ) -> Vec<String> {
        Vec::new()
    }

    fn fresh_only(&self, _: &FlintWorld) -> Vec<String> {
        Vec::new()
    }

    fn capture_input(
        &self,
        _: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        None
    }

    fn restore_input(
        &self,
        _: InputSection<'_>,
        _: &FlintWorld,
        _: &InputFiles,
    ) -> Option<OwnedInput> {
        None
    }

    fn knobs(&self) -> &'static [Knob] {
        &KNOBS
    }

    fn knob_mut(&mut self, key: &str) -> Option<KnobMut<'_>> {
        match key {
            "occlusion" => Some(KnobMut::Bool(&mut self.occlusion)),
            "prepass" => Some(KnobMut::Bool(&mut self.prepass)),
            _ => None,
        }
    }

    fn models(&self) -> Option<&dyn flint_render::feature::FeatureModels> {
        None
    }

    fn models_mut(&mut self) -> Option<&mut dyn flint_render::feature::FeatureModels> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The cards', the cull's and the pyramid's modules (#1935) each parse
    /// and validate.
    #[test]
    fn the_impostor_shader_parses_and_validates() {
        for src in [source(), cull_source(), pyramid_source()] {
            let module = naga::front::wgsl::parse_str(&src)
                .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
            naga::valid::Validator::new(
                naga::valid::ValidationFlags::all(),
                naga::valid::Capabilities::all(),
            )
            .validate(&module)
            .unwrap_or_else(|e| panic!("{}", e.emit_to_string(&src)));
        }
    }

    #[test]
    fn the_structs_are_the_sizes_the_shader_declares() {
        assert_eq!(std::mem::size_of::<ImpostorInstance>(), 48);
        assert_eq!(std::mem::size_of::<KindUniforms>(), 48);
        assert_eq!(std::mem::size_of::<FrameUniforms>(), 32);
        // CullView: a matrix, six planes, the pyramid; inside its slot
        assert_eq!(std::mem::size_of::<CullView>(), 176);
        assert!(std::mem::size_of::<CullView>() as u64 <= CULL_SLOT);
        // CanopyLook (#1936): three vec4s an elevation, misc, thin
        assert_eq!(
            std::mem::size_of::<canopy::CanopyLook>(),
            16 * (3 * canopy::ELEVATIONS + 2)
        );
    }

    /// A camera draws the forest tiles in view past the band's start,
    /// neighbours joined, nearest first; and a tile past the band's end is
    /// its canopy's alone, so its cards are left out (#1936).
    #[test]
    fn forest_tiles_draw_past_their_band_nearest_first() {
        let tile = |x: f32| {
            (
                [x, 0.0, 10.0],
                [x - 64.0, 0.0, -54.0],
                [x + 64.0, 20.0, 74.0],
            )
        };
        let tiles = [
            tile(500.0),
            tile(1300.0),
            tile(1428.0),
            tile(2000.0),
            tile(-1500.0),
        ];
        let eye = [0.0, 2.0, 10.0];
        let view = flint_render::Camera {
            position: flint_core::Vec3::new(eye[0], eye[1], eye[2]),
            target: flint_core::Vec3::new(100.0, 2.0, 10.0),
            far: 5000.0,
            ..Default::default()
        };
        let frustum = flint_render::Frustum::from_view_projection(&view.view_projection_matrix());
        let band = crate::scatter::band_of(1200.0);
        // 500 m is still cards; the one behind the camera is out of view
        assert_eq!(canopy_runs(&tiles, band, eye, &frustum, 1.0), vec![1..4]);
        // At twice the scale every tile is nearer than the band
        assert!(canopy_runs(&tiles, band, eye, &frustum, 2.0).is_empty());
        // Past 1,500 m the cards are left out; through the band they stay
        assert!(!past_canopy(Some(tiles[1].0), band, eye, 1.0));
        assert!(past_canopy(Some(tiles[3].0), band, eye, 1.0));
        assert!(!past_canopy(None, band, eye, 1.0));
        assert!(!past_canopy(Some(tiles[3].0), [0.0, 0.0], eye, 1.0));
    }

    /// Each tile's share of the cull's list starts at a multiple of the
    /// storage alignment and holds its trees, and a binding as wide as the
    /// widest share fits at the last start (#1935).
    #[test]
    fn each_tiles_share_of_the_list_is_aligned_and_holds_its_trees() {
        let tile = |range: std::ops::Range<u32>| Tile {
            range,
            min: [0.0; 3],
            max: [0.0; 3],
            from: ALWAYS[0],
        };
        let tiles = [tile(0..70), tile(70..71), tile(71..199), tile(199..202)];
        let (first, len, widest) = tile_shares(&tiles, 64);
        // Each a count and its trees: 71, 2, 129 and 4 entries
        assert_eq!(first, vec![0, 128, 192, 384]);
        assert_eq!(widest, 129);
        assert_eq!(len, 384 + 129);
        for (t, f) in tiles.iter().zip(&first) {
            assert_eq!(f % 64, 0);
            assert!(f + 1 + (t.range.end - t.range.start) <= len);
        }
        // Unaligned, the shares lie end to end
        assert_eq!(tile_shares(&tiles, 1).0, vec![0, 71, 73, 202]);
    }

    /// A cascade draws the tiles in its own view (#1935), not the camera's:
    /// those outside it are left out, neighbours joined into one draw, and
    /// a tile all meshes from the camera draws nothing.
    #[test]
    fn a_shadow_view_draws_the_tiles_in_its_own_frustum_joined() {
        let mut trees: Vec<_> = [10.0, 140.0, 270.0, 900.0]
            .iter()
            .map(|&x| ImpostorInstance::new([x, 0.0, 10.0], 1.0, 0.0, ALWAYS))
            .collect();
        let tiles = tile(&mut trees, 3.0, 3.0);
        assert_eq!(tiles.len(), 4);
        // An orthographic view from above over x in 0..300
        let ortho = |lo: f32, hi: f32| {
            let s = 2.0 / (hi - lo);
            [
                [s, 0.0, 0.0, 0.0],
                [0.0, 0.0, -0.001, 0.0],
                [0.0, 1.0 / 50.0, 0.0, 0.0],
                [-(hi + lo) / (hi - lo), 0.0, 0.5, 1.0],
            ]
        };
        let runs = |m: [[f32; 4]; 4], eye: [f32; 3], scale: f32, tiles: &[Tile]| {
            let mut out = Vec::new();
            let frustum = flint_render::Frustum::from_view_projection(&m);
            shadow_runs(tiles, eye, &frustum, scale, |r| out.push(r));
            out
        };
        assert_eq!(runs(ortho(0.0, 300.0), [0.0; 3], 1.0, &tiles), vec![0..3]);
        assert_eq!(
            runs(ortho(800.0, 1000.0), [0.0; 3], 1.0, &tiles),
            vec![3..4]
        );
        assert_eq!(runs(ortho(0.0, 1000.0), [0.0; 3], 1.0, &tiles), vec![0..4]);
        // Trees handed over at 300 m: from the origin the near ones are
        // meshes, so the run starts past them
        let mut near: Vec<_> = [10.0, 140.0, 500.0]
            .iter()
            .map(|&x| ImpostorInstance::new([x, 0.0, 10.0], 1.0, 0.0, [300.0, 340.0]))
            .collect();
        let near_tiles = tile(&mut near, 3.0, 3.0);
        let everything = ortho(-1000.0, 1000.0);
        assert_eq!(runs(everything, [0.0; 3], 1.0, &near_tiles), vec![2..3]);
        // Not yet told the draw-distance scale (0): nothing is left out
        assert_eq!(runs(everything, [0.0; 3], 0.0, &near_tiles), vec![0..3]);
    }

    /// An orthographic view down the sun's direction: its depth axis turned
    /// round is toward the sun.
    #[test]
    fn a_cascades_depth_axis_points_away_from_the_sun() {
        // Looking along -Y (the sun overhead): depth grows as y falls
        let m = [
            [1.0, 0.0, 0.0, 0.0],
            [0.0, 0.0, -0.01, 0.0],
            [0.0, 1.0, 0.0, 0.0],
            [0.0, 0.0, 0.5, 1.0],
        ];
        let l = toward_light(&m);
        assert!((l[1] - 1.0).abs() < 1e-6, "{l:?}");
    }

    /// A far ring's cards (#1944) fall into squares of `FAR_TILE`: four
    /// trees across 400 m are one draw, where 128 m squares made them three.
    #[test]
    fn a_far_rings_cards_are_tiled_coarser() {
        let mut trees: Vec<_> = [10.0, 140.0, 300.0, 410.0]
            .iter()
            .map(|&x| ImpostorInstance::new([x, 0.0, 10.0], 1.0, 0.0, ALWAYS))
            .collect();
        assert_eq!(tile(&mut trees.clone(), 3.0, 3.0).len(), 4);
        let far = tile_by(&mut trees, 3.0, 3.0, FAR_TILE);
        assert_eq!(far.len(), 1);
        assert_eq!(far[0].range, 0..4);
    }

    /// Trees fall into their squares with their ranges and boxes, and a
    /// camera draws the squares in view nearest first, none whose trees
    /// are all still meshes.
    #[test]
    fn tiles_are_drawn_nearest_first_and_only_where_cards_are() {
        let mut trees = vec![
            ImpostorInstance::new([10.0, 0.0, 10.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([500.0, 0.0, 10.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([20.0, 0.0, 20.0], 1.0, 0.0, [300.0, 340.0]),
            ImpostorInstance::new([900.0, 0.0, 10.0], 1.0, 0.0, ALWAYS),
        ];
        let tiles = tile(&mut trees, 3.0, 3.0);
        assert_eq!(tiles.len(), 3);
        assert_eq!(
            tiles[0].range,
            0..2,
            "the two near the origin share a square"
        );
        assert_eq!(tiles[0].max[1], 6.0);
        assert_eq!(tiles[2].from, ALWAYS[0]);
        // A camera at the origin looking down +x sees all three squares
        let eye = [0.0, 2.0, 10.0];
        let view = flint_render::Camera {
            position: flint_core::Vec3::new(eye[0], eye[1], eye[2]),
            target: flint_core::Vec3::new(100.0, 2.0, 10.0),
            far: 5000.0,
            ..Default::default()
        };
        let frustum = flint_render::Frustum::from_view_projection(&view.view_projection_matrix());
        let order = tiles_in_order(&tiles, eye, &frustum, 1.0);
        // The square at the origin is all meshes from 10 m: left out
        assert_eq!(order, vec![1, 2]);
        // At half the scale its trees hand over by 150 m: 500 m is cards
        let order = tiles_in_order(&tiles, eye, &frustum, 0.5);
        assert_eq!(order, vec![1, 2]);
    }

    /// Past its rule's thinning distance a forest keeps the share of its
    /// trees `from / distance` says, by rank, each leaving tree shrinking
    /// away rather than vanishing, the rest widened to cover.
    #[test]
    fn a_forest_thins_by_rank_with_distance_and_its_trees_shrink_away() {
        let trees: Vec<ImpostorInstance> = (0..1000)
            .map(|i| {
                ImpostorInstance::new([0.0; 3], 1.0, 0.0, [300.0, 340.0])
                    .thinned(i as f32 / 1000.0, 800.0)
            })
            .collect();
        let kept = |d: f32| trees.iter().filter(|t| t.shown_at(d).0 > 0.0).count();
        let whole = |d: f32| trees.iter().filter(|t| t.shown_at(d).0 == 1.0).count();
        assert_eq!(
            whole(500.0),
            1000,
            "nearer than its start: every tree, whole"
        );
        assert_eq!(whole(800.0), 1000);
        // At twice the start half are whole, a few more on their way out
        assert!((500..=501).contains(&whole(1600.0)), "{}", whole(1600.0));
        assert!((600..=660).contains(&kept(1600.0)), "{}", kept(1600.0));
        assert!((250..=251).contains(&whole(3200.0)), "{}", whole(3200.0));
        // The tree ranked 0.3 is whole to 2,666 m (keep 0.3), shrinking at
        // 3,077 m (keep 0.26) and gone by 3,500 m (keep under 0.3 / 1.3)
        let t = trees[300];
        assert_eq!(t.shown_at(2600.0).0, 1.0);
        let going = t.shown_at(3077.0).0;
        assert!(going > 0.0 && going < 1.0, "{going}");
        assert_eq!(t.shown_at(3500.0).0, 0.0);
        // The ones kept widen by the root of the share gone, to a limit
        assert!((t.shown_at(1600.0).1 - 2f32.sqrt()).abs() < 1e-5);
        assert_eq!(trees[0].shown_at(100_000.0).1, MAX_WIDEN);
        // A rule that doesn't thin keeps all at every distance
        let plain = ImpostorInstance::new([0.0; 3], 1.0, 0.0, [300.0, 340.0]);
        assert_eq!(plain.shown_at(100_000.0), (1.0, 1.0));
    }

    /// The yaw the card turns by is the transform's: a tree turned 90
    /// degrees has its +X along -Z (`x' = c x + s z, z' = -s x + c z`).
    #[test]
    fn a_turned_tree_carries_its_cos_and_sin() {
        let t = ImpostorInstance::new([1.0, 2.0, 3.0], 2.0, 90.0, [300.0, 340.0]);
        assert!((t.turn[0]).abs() < 1e-6 && (t.turn[1] - 1.0).abs() < 1e-6);
        assert_eq!(t.base, [1.0, 2.0, 3.0, 2.0]);
        assert_eq!(&t.turn[2..], &[300.0, 340.0]);
    }
}
