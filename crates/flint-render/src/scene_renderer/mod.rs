//! Scene renderer - converts FlintWorld entities to GPU meshes

use crate::gpu_counts::{CountedDevice, CountedQueue};
mod assets;
mod binding;
mod capture;
mod describe;
mod draw_list;
mod draw_times;
mod draws;
mod extract;
mod features;
mod fog_veil;
mod frame;
mod grass;
mod grass_ground;
mod helpers;
mod instancing;
mod lights;
mod msaa;
mod overdraw;
mod particles;
mod pipelines;
mod post;
mod render_passes;
mod selection;
mod skinning;
mod sky;
mod splines;
mod stats;
mod style_mask;
mod terrain;
mod views;
mod water;

pub use binding::{BoundGrass, BoundScene, SceneBinding};
pub use capture::HeldFrameCapture;
pub use describe::FrameHost;
pub use draw_list::Blend;
use draw_list::{Draw, DrawItem, DrawList, Layer, Slot, Stage, VertexStage};
pub use draw_times::DrawTimesRead;
pub(crate) use features::ItemSink;
pub(crate) use fog_veil::{FOG_VEIL_BLEND, FOG_VEIL_FORMAT};
pub use frame::{DrawControls, DrawLimit, FrameInputs, SteppedPass, View2d};
pub use grass_ground::{load_grass_ground_in, load_scene_grass_ground, LoadedGrassGround};
pub use particles::load_scene_particle_textures;
use post::next_post_config_generation;
use render_passes::RenderPhase;
pub use splines::{load_scene_splines, LoadedSplines, SplineCollider};
pub use terrain::TerrainSplat;

pub use lights::LightingLevers;
use skinning::{CachedBoneBind, SHADOW_BONE_KEY};

use crate::bind_cache::{ArenaSlot, TransformArena};
use crate::bitmap_font::BitmapFont;
use crate::camera::Camera;
use crate::context::RenderContext;
use crate::debug::{DebugMode, DebugState};
use crate::gpu_mesh::MeshCache;
use crate::grass_pipeline::{
    GrassEntityPosition, GrassGround, GrassHeight, GrassInstanceGpu, MAX_GRASS_ENTITIES,
};
use crate::particle_pipeline::{ParticleBuffers, ParticleDrawCall};
use crate::pipeline::{MaterialUniforms, SceneLayouts, TransformUniforms};
use crate::postprocess::{
    PostProcessConfig, PostProcessPipeline, PostProcessResources, HDR_FORMAT,
};
use crate::primitives::create_grid_mesh;
use crate::shadow::{ShadowPass, DEFAULT_SHADOW_RESOLUTION};
use crate::sprite2d_pipeline::Sprite2dInstanceGpu;
use crate::texture_cache::TextureCache;
use crate::wooze_pipeline::{grow_bounds, DriftUniforms, ShallowWoozeDraw, ShallowWoozeUniforms};
use flint_core::components as comp;
use flint_core::Transform;
use flint_ecs::FlintWorld;
use flint_import::ImportResult;
use pipelines::{Present, ScenePipelines};
use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::Arc;

/// A scope and the `scene_dir` it was made for.
type AssetScopeFor = (
    Option<std::path::PathBuf>,
    Arc<flint_core::project::AssetScope>,
);

/// Default main-pass clear colour (linear RGBA), matching the historical
/// dark slate background.
pub const DEFAULT_CLEAR_COLOR: [f32; 4] = [0.1, 0.1, 0.15, 1.0];

/// The base colour of an imported model's mesh that has no material: the
/// green the first demo's `furniture` drew in, kept when the renderer stopped
/// naming archetypes (#751) so a material-less model looks as it did.
pub(super) const MODEL_FALLBACK_COLOR: [f32; 4] = [0.27, 1.0, 0.53, 1.0];

/// [`MODEL_FALLBACK_COLOR`] for a skinned model: the first demo's
/// `character` yellow.
pub(super) const SKINNED_MODEL_FALLBACK_COLOR: [f32; 4] = [1.0, 1.0, 0.27, 1.0];

/// A single draw call with its own GPU resources
#[allow(dead_code)]
pub(super) struct DrawCall {
    // GPU handles are `Arc`s so the per-entity caches below can hand the
    // same buffers and bind groups to every frame's draw list. Since wgpu
    // 24 every handle is `Clone` too, but #960 kept the `Arc`s: the draw
    // list clones these every frame, and in wgpu 30 a `Buffer` clone is two
    // reference counts (the handle's and its map context's) where an `Arc`
    // is one, while a `BindGroup` clone is one either way. They aren't keys
    // (`BindCache` keys on the handles themselves), so nothing is gained.
    vertex_buffer: Arc<wgpu::Buffer>,
    index_buffer: Arc<wgpu::Buffer>,
    index_count: u32,
    is_wireframe: bool,
    transform: TransformTarget,
    transform_bind_group: Arc<wgpu::BindGroup>,
    material_buffer: Arc<MaterialBuffer>, // kept alive for bind group
    material_bind_group: Arc<wgpu::BindGroup>,
    model: [[f32; 4]; 4],
    model_inv_transpose: [[f32; 4]; 4],
    sort_depth: f32,
    /// World-space bounds for frustum culling. `None` draws are never culled.
    world_aabb: Option<([f32; 3], [f32; 3])>,
    /// World-space bounds of a draw that isn't culled by them (a
    /// procedural box), for the per-entity style scissor (#385): it reads
    /// `world_aabb`, else these.
    style_aabb: Option<([f32; 3], [f32; 3])>,
    /// The camera distances this draw is drawn at: its mesh's level of detail
    /// and the entity's `lod.draw_distance`. `None` draws at every distance.
    lod: Option<DrawLod>,
    /// Drawn with no face culled, in the scene and shadow passes: its
    /// material is glTF `doubleSided` (#623).
    double_sided: bool,
    /// One of a `model`'s meshes (imported, made by a spec, or a runtime
    /// mesh): what may join an instanced batch (#1824). A procedural box
    /// draws alone: blockout boxes lie flush on each other (a kerb on a
    /// road), and a batch would change which wins their depth ties.
    model_mesh: bool,
}

/// A draw's level of detail in world space: the band of camera distances it
/// draws in, measured to the closest point of `ref_min..ref_max` (the box
/// every level of its group shares, so the levels hand over cleanly).
#[derive(Clone, Copy, Debug)]
pub(super) struct DrawLod {
    pub band: flint_import::LodBand,
    pub ref_min: [f32; 3],
    pub ref_max: [f32; 3],
}

impl DrawLod {
    /// Whether a camera at `eye` draws it, under the renderer's scales.
    pub fn visible_from(&self, eye: [f32; 3], lod_scale: f32, draw_scale: f32) -> bool {
        let d = distance_to_box(eye, self.ref_min, self.ref_max);
        self.band.visible_at(d, lod_scale, draw_scale)
    }
}

/// Distance from `p` to the closest point of the box (0 inside it).
pub(super) fn distance_to_box(p: [f32; 3], min: [f32; 3], max: [f32; 3]) -> f32 {
    let mut d2 = 0.0;
    for i in 0..3 {
        let v = (min[i] - p[i]).max(0.0).max(p[i] - max[i]);
        d2 += v * v;
    }
    d2.sqrt()
}

/// The renderer's distance levers (#56). `lod_scale` multiplies every level
/// switch distance (below 1 a model drops to its simpler levels sooner);
/// `draw_distance_scale` multiplies every draw distance (below 1 far things
/// stop drawing sooner). They are the quality keys `lod_scale` and
/// `draw_distance_scale` (#1149), which the renderer keeps in its
/// [`QualitySettings`](crate::QualitySettings): both start at 1, or at
/// their aliases `FLINT_LOD_SCALE` / `FLINT_DRAW_DISTANCE_SCALE`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LodSettings {
    pub lod_scale: f32,
    pub draw_distance_scale: f32,
}

impl Default for LodSettings {
    fn default() -> Self {
        Self {
            lod_scale: 1.0,
            draw_distance_scale: 1.0,
        }
    }
}

impl LodSettings {
    /// The smallest scale accepted: zero would draw only the last level and
    /// nothing with a draw distance.
    pub const MIN_SCALE: f32 = flint_core::quality::MIN_DISTANCE_SCALE;

    /// The defaults under the aliases `FLINT_LOD_SCALE` and
    /// `FLINT_DRAW_DISTANCE_SCALE`, as
    /// [`QualitySettings::from_env`](crate::QualitySettings::from_env) reads
    /// them. A value under [`Self::MIN_SCALE`] warns (the table's minimum).
    pub fn from_env() -> Self {
        Self::of(&crate::QualitySettings::from_env())
    }

    /// The levers a quality setting holds.
    pub fn of(q: &crate::QualitySettings) -> Self {
        Self {
            lod_scale: q.lod_scale,
            draw_distance_scale: q.draw_distance_scale,
        }
    }
}

/// Transform + material GPU resources of one draw of one entity, kept
/// across frames. `update_from_world` used to rebuild every draw call from
/// scratch each frame (buffers, bind groups, even a private copy of the
/// vertex data), which cost more CPU than the draws themselves once a scene
/// had a few hundred entities. The transform buffer is rewritten every frame
/// by `update_per_frame_uniforms` anyway; the material side is rebuilt only
/// when `material_key` (uniforms + texture identity) changes.
pub(super) struct CachedDrawBinds {
    /// Its slot in the cache's transform arena (#139).
    pub transform: TransformTarget,
    pub transform_bind_group: Arc<wgpu::BindGroup>,
    pub material_buffer: Arc<MaterialBuffer>,
    pub material_bind_group: Arc<wgpu::BindGroup>,
    pub material_key: u64,
    /// `extract_frame` of the last frame that used this entry; stale entries
    /// (despawned entities, swapped models) are evicted after extraction.
    pub touched: u64,
}

/// One material's uniform buffer and bind group, shared by every draw whose
/// `material_key` matches. A city is thousands of entities but only a few
/// hundred looks. Sharing began as the fix for wgpu 23's DX12 sampler heap
/// (2048 slots, every bind group's samplers copied in), which one bind group
/// per entity ran dry at about 512 entities (Capitol #525). Since #577 a
/// material bind group holds no samplers at all (they share the light
/// group's `material_sampler`), so the number of looks has no DX12 cap;
/// sharing still saves a buffer and a bind group per entity. The buffer's
/// per-frame fields (debug mode, tonemapping) are the same for every draw,
/// so sharing it is safe.
pub(super) struct SharedMaterial {
    pub buffer: Arc<MaterialBuffer>,
    pub bind_group: Arc<wgpu::BindGroup>,
    pub touched: u64,
}

/// The per-draw binds and the shared materials they point at.
#[derive(Default)]
pub(super) struct DrawBindCache {
    pub draws: HashMap<(flint_core::EntityId, u32), CachedDrawBinds>,
    pub materials: HashMap<u64, SharedMaterial>,
    /// The draws' transform uniforms, a slot each (#139).
    pub arena: TransformArena,
}

impl DrawBindCache {
    pub fn clear(&mut self) {
        for (_, entry) in self.draws.drain() {
            entry.transform.free_in(&mut self.arena);
        }
        self.materials.clear();
    }

    /// Drop the entries and materials no draw used in `frame`.
    pub fn retain_frame(&mut self, frame: u64) {
        let arena = &mut self.arena;
        self.draws.retain(|_, c| {
            let keep = c.touched == frame;
            if !keep {
                c.transform.free_in(arena);
            }
            keep
        });
        // Kept a little past their last draw: a living prop's leaves flick
        // between a few shared tints (#212), which shouldn't remake a buffer and
        // a bind group each time one goes unused for a frame.
        self.materials
            .retain(|_, m| frame.saturating_sub(m.touched) < MATERIAL_GRACE_FRAMES);
    }
}

/// Where a draw's transform uniforms are written each frame.
#[derive(Clone)]
pub(super) enum TransformTarget {
    /// A buffer of the draw's own: draws made fresh each frame (the grid,
    /// debug overlays).
    Own(Arc<wgpu::Buffer>),
    /// A slot in the draw bind cache's arena, uploaded a page at a time
    /// instead of a write per draw (#139).
    Slot(ArenaSlot),
}

impl TransformTarget {
    /// Write `uniforms` for this frame: at once into a buffer of the draw's
    /// own, or staged in `arena` for its page's one upload.
    fn write(&self, queue: &wgpu::Queue, arena: &mut TransformArena, uniforms: &TransformUniforms) {
        match self {
            TransformTarget::Own(buffer) => {
                queue.write_buffer_counted(buffer, 0, bytemuck::bytes_of(uniforms));
            }
            TransformTarget::Slot(slot) => arena.stage(*slot, bytemuck::bytes_of(uniforms)),
        }
    }

    /// Put shallow wooze's drift in the rest of the slot (#215). Only cached draws
    /// have the room, and only they can have drift.
    fn write_wooze(&self, arena: &mut TransformArena, wooze: &ShallowWoozeUniforms) {
        if let TransformTarget::Slot(slot) = self {
            arena.stage_at(
                *slot,
                std::mem::size_of::<TransformUniforms>(),
                bytemuck::bytes_of(wooze),
            );
        }
    }

    fn free_in(&self, arena: &mut TransformArena) {
        if let TransformTarget::Slot(slot) = self {
            arena.free(*slot);
        }
    }
}

/// A material's uniform buffer, and the per-frame flags (debug mode,
/// tonemapping) last written into it. They change only when a debug view
/// or the HDR chain does, so they're written then and not every frame
/// (#139).
pub(super) struct MaterialBuffer {
    buffer: wgpu::Buffer,
    /// `debug_mode << 32 | enable_tonemapping` as last written; `u64::MAX`
    /// before the first frame.
    flags: std::sync::atomic::AtomicU64,
}

impl MaterialBuffer {
    fn new(buffer: wgpu::Buffer) -> Self {
        Self {
            buffer,
            flags: std::sync::atomic::AtomicU64::new(u64::MAX),
        }
    }

    /// Write `debug_mode` and `enable_tonemapping` (byte offsets 28 and 32:
    /// base_color(16) + metallic(4) + roughness(4) + use_vertex_color(4))
    /// when they differ from what's there.
    fn write_flags(&self, queue: &wgpu::Queue, debug_mode: u32, tonemapping: u32) {
        let want = (debug_mode as u64) << 32 | tonemapping as u64;
        if self.flags.swap(want, std::sync::atomic::Ordering::Relaxed) != want {
            queue.write_buffer_counted(
                &self.buffer,
                28,
                bytemuck::cast_slice(&[debug_mode, tonemapping]),
            );
        }
    }
}

impl std::ops::Deref for MaterialBuffer {
    type Target = wgpu::Buffer;

    fn deref(&self) -> &wgpu::Buffer {
        &self.buffer
    }
}

/// One uploaded procedural box, shared by every `bounds` entity with the
/// same size/colour/wireframe (a tiled park is mostly identical boxes).
pub(super) struct CachedBoxMesh {
    pub vertex_buffer: Arc<wgpu::Buffer>,
    pub index_buffer: Arc<wgpu::Buffer>,
    pub index_count: u32,
}

/// Whether `draw` may be inside `frustum`. Draws without bounds always are.
pub(super) fn draw_visible(draw: &DrawCall, frustum: &crate::frustum::Frustum) -> bool {
    draw.world_aabb
        .map_or(true, |(min, max)| frustum.aabb_visible(min, max))
}

/// The bounds of a skinned mesh whose bind-pose box is `min..max` once
/// posed by `bones` (#385). A skinned vertex is a weighted blend of its
/// position under up to four bone matrices; with weights summing to one
/// the blend lies in the box around every bone's image of the bind-pose
/// box. The bind-pose box itself (identity bones) and the origin (a bone
/// slot never written reads as zero) are in too, so the bound holds
/// whichever slots a vertex names.
pub(super) fn posed_aabb(
    bones: &[[[f32; 4]; 4]],
    min: [f32; 3],
    max: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let mut lo = [0.0f32; 3];
    let mut hi = [0.0f32; 3];
    for i in 0..3 {
        lo[i] = min[i].min(0.0);
        hi[i] = max[i].max(0.0);
    }
    for bone in bones {
        let (a, b) = transform_aabb(bone, min, max);
        for i in 0..3 {
            lo[i] = lo[i].min(a[i]);
            hi[i] = hi[i].max(b[i]);
        }
    }
    (lo, hi)
}

/// The world-space AABB enclosing a local AABB under `model` (column-major),
/// by Arvo's method: exact for the transformed box, never too small.
pub(super) fn transform_aabb(
    model: &[[f32; 4]; 4],
    min: [f32; 3],
    max: [f32; 3],
) -> ([f32; 3], [f32; 3]) {
    let mut out_min = [model[3][0], model[3][1], model[3][2]];
    let mut out_max = out_min;
    for row in 0..3 {
        for col in 0..3 {
            let a = model[col][row] * min[col];
            let b = model[col][row] * max[col];
            out_min[row] += a.min(b);
            out_max[row] += a.max(b);
        }
    }
    (out_min, out_max)
}

/// FNV-1a over a few byte slices: a cheap, stable key for the draw caches.
pub(super) fn hash_parts(parts: &[&[u8]]) -> u64 {
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    for part in parts {
        for b in part.iter() {
            h ^= *b as u64;
            h = h.wrapping_mul(0x0000_0100_0000_01b3);
        }
        h ^= 0xff;
        h = h.wrapping_mul(0x0000_0100_0000_01b3);
    }
    h
}

/// How long a material nothing draws with stays in the cache: about 2 s.
const MATERIAL_GRACE_FRAMES: u64 = 120;

/// The `draw_bind_cache` key bit that keeps a skinned draw's binds apart
/// from a static draw's of the same entity and sub-mesh index.
pub(super) const SKINNED_DRAW_KEY: u32 = 1 << 31;

/// A draw call for a skinned mesh (has bone bind group). Everything in it
/// is shared or cached: until #121 each frame made each skinned sub-mesh
/// four buffers (two of them copies of the mesh) and three bind groups,
/// which Firefox's WebGPU paid for in garbage collection.
#[allow(dead_code)]
struct SkinnedDrawCall {
    vertex_buffer: Arc<wgpu::Buffer>,
    index_buffer: Arc<wgpu::Buffer>,
    index_count: u32,
    transform: TransformTarget,
    transform_bind_group: Arc<wgpu::BindGroup>,
    material_buffer: Arc<MaterialBuffer>,
    material_bind_group: Arc<wgpu::BindGroup>,
    bone_bind_group: Arc<wgpu::BindGroup>,
    /// What the shadow pass binds: `bone_bind_group`, unless the entity has
    /// shadow bones of its own (`write_entity_shadow_bones`).
    shadow_bone_bind_group: Arc<wgpu::BindGroup>,
    /// Unique-edge index buffer for wireframe debug modes (shares the
    /// skinned vertex buffer, so the lines follow the animated pose).
    wire_index_buffer: Option<wgpu::Buffer>,
    wire_index_count: u32,
    model: [[f32; 4]; 4],
    model_inv_transpose: [[f32; 4]; 4],
    sort_depth: f32,
    /// World-space bounds of the posed mesh (#385): its bind-pose box
    /// under every bone matrix, which holds any blend of them. `None`
    /// when the bones aren't known on the CPU.
    world_aabb: Option<([f32; 3], [f32; 3])>,
    /// As [`DrawCall::double_sided`].
    double_sided: bool,
    /// Translucent only for its soft edge (#582): it still casts a whole
    /// shadow, since softness is how the outline looks to the eye, not how
    /// much light the body stops.
    soft_edge_only: bool,
}

/// A draw of one part of one echo. It reads the entity's transform slot rather
/// than having one of its own, and a material shared by content.
struct EchoDrawCall {
    vertex_buffer: Arc<wgpu::Buffer>,
    index_buffer: Arc<wgpu::Buffer>,
    index_count: u32,
    transform_bind_group: Arc<wgpu::BindGroup>,
    material_buffer: Arc<MaterialBuffer>,
    material_bind_group: Arc<wgpu::BindGroup>,
    bone_bind_group: Arc<wgpu::BindGroup>,
    /// Where the entity stands, since all its echoes sort as one.
    origin: [f32; 3],
    /// Which echo: they draw in this order, so farthest from now first.
    echo: usize,
    sort_depth: f32,
}

/// Configuration for creating a SceneRenderer
pub struct RendererConfig {
    /// Show the ground-plane grid (useful for debug/inspection modes)
    pub show_grid: bool,
    /// MSAA sample count for the scene passes: 1 (off, the default) or 4
    /// (ADR 0058). Anything else is clamped to 1 with a warning. Post/
    /// shadow/blit passes stay single-sample; depth consumers read a
    /// sample-0 resolve.
    pub sample_count: u32,
    /// The render features it draws (ADR 0141, #1736), in the launcher's
    /// package order: what the packages' makers made for this renderer
    /// (`flint_package::render::RenderFeatures`). None: the kernel's frame.
    pub features: Vec<Box<dyn crate::feature::RenderFeature>>,
    /// What draws the frame as several views laid on one page (ADR 0141
    /// section 13, #1739): the package's that registered one
    /// (`flint_package::render::RenderFeatures::composer`). None: the
    /// frame is one view.
    pub composer: Option<Box<dyn crate::view_composer::ViewComposer>>,
}

impl Default for RendererConfig {
    fn default() -> Self {
        Self {
            show_grid: false,
            sample_count: 1,
            features: Vec::new(),
            composer: None,
        }
    }
}

/// Renders a FlintWorld to the screen
pub struct SceneRenderer {
    /// The bind group layouts every scene pipeline is made against, made once.
    layouts: SceneLayouts,
    /// Every pipeline that bakes in the MSAA sample count, and that count,
    /// replaced whole by `set_msaa` (ADR 0118, #735).
    pipelines: ScenePipelines,
    /// The render features it draws (ADR 0141, #1736), each with its
    /// kinds as draw-list slots.
    features: features::FeatureSet,
    /// Shallow wooze (#215): each entity's drift this frame, from the caller.
    /// Its pipelines are in `pipelines`, built when the first draw needs them.
    shallow_wooze: HashMap<flint_core::EntityId, ShallowWoozeDraw>,
    /// The placeholder box each archetype's `bounds` draws as, from the
    /// schemas the scene was bound with ([`SceneBinding::with_archetypes`],
    /// #751); an archetype not here draws grey.
    archetype_visuals: HashMap<String, flint_schema::ArchetypeVisual>,
    mesh_cache: MeshCache,
    /// Per-(entity, sub-mesh) transform/material resources reused across
    /// frames; see `CachedDrawBinds`.
    draw_bind_cache: DrawBindCache,
    /// The frame's instanced batches of opaque statics (#1824).
    instancing: instancing::Instancing,
    /// Uploaded procedural boxes keyed by size/colour/wireframe.
    box_mesh_cache: HashMap<u64, CachedBoxMesh>,
    /// Bumped once per `update_from_world`; stamps cache entries.
    extract_frame: u64,
    /// Runtime meshes uploaded as ray targets, by name (ADR 0105).
    ray_meshes: HashMap<String, Arc<flint_geometry::ray_mesh::RayMesh>>,
    /// Bumped whenever a runtime mesh is uploaded, removed, or made or
    /// unmade a ray target, so a host can tell when to look again (#1222)
    runtime_mesh_generation: u64,
    /// Where the ray targets stood at the last `update_from_world`.
    ray_scene: Arc<flint_geometry::ray_mesh::RayScene>,
    grid_draw: Option<DrawCall>,
    /// The frame's draws, one list of items every pass filters (ADR 0118
    /// decision 4, #737): static, skinned, echo, billboard, terrain and
    /// particle draws, culled per camera by flags.
    draws: DrawList,
    debug_state: DebugState,
    wireframe_overlay_draws: Vec<DrawCall>,
    normal_arrow_draws: Vec<DrawCall>,
    skeleton_overlay_draws: Vec<DrawCall>,
    tonemapping_enabled: bool,
    /// The light uniforms, their bind group, and the scene's lighting
    /// levers (ADR 0118, #736).
    lights: lights::LightState,
    texture_cache: Option<TextureCache>,
    shadow_pass: Option<ShadowPass>,
    selected_entity: Option<flint_core::EntityId>,
    /// Each entity's children, as the last `update_from_world` saw them,
    /// so the selection outline covers a selected entity's subtree (#602)
    entity_children: HashMap<flint_core::EntityId, Vec<flint_core::EntityId>>,
    /// The selection outline's pipelines and mask, made the first frame
    /// something is selected (#602)
    selection_outline: Option<crate::selection_outline::SelectionOutline>,
    /// The procedural sky and the texture skybox (ADR 0118, #736).
    sky: sky::SkyRenderer,
    /// The loaded terrain's chunk draws and material (ADR 0118, #736).
    terrain: terrain::TerrainRenderer,
    camera_frustum: Option<crate::frustum::Frustum>,
    /// Draws the last `render_to` set aside by level of detail
    lod_culled: u32,
    /// Grass (ADR 0089, 0092): the compute scatter's and the draw's
    /// resources and the ground it grows on (ADR 0118, #736).
    grass: grass::GrassRenderer,
    /// Times the frame's phases on the GPU, while timing is on (ADR 0108)
    gpu_timer: Option<crate::gpu_timer::GpuTimer>,
    /// The process's GPU calls as `frame_submitted` last read them, and
    /// what the frame it ended made (#1091, `gpu_counts`).
    gpu_calls_at: crate::gpu_counts::GpuCalls,
    frame_gpu_calls: crate::gpu_counts::GpuCalls,
    /// Frames submitted, and of them those that created any GPU object.
    gpu_frames: (u64, u64),
    /// The frame being described (#1084), only after `describe_next_frame`;
    /// `None` costs a frame nothing (`describe.rs`)
    frame_log: Option<Box<crate::frame_capture::FrameLog>>,
    /// The frame being captured (#1085): its targets' copies so far. `None`
    /// unless `capture_next_frame` asked.
    frame_taps: Option<Box<crate::frame_taps::FrameTaps>>,
    /// The parts a host skips or repeats by label (#1317,
    /// `set_pass_knobs`). `None` unless a host asked: a part then asks one
    /// `Option`.
    pass_knobs: Option<Box<crate::pass_knobs::KnobRun>>,
    /// A replay's per-draw GPU times (#1203): nothing unless its draw
    /// controls name draws to time.
    draw_times: draw_times::DrawTimes,
    /// A replay's overdraw view of the scene pass (#1203).
    overdraw: overdraw::Overdraw,
    /// The view composer and each of its views (ADR 0120, ADR 0141
    /// section 13): comic panels' page
    views: views::ViewState,
    /// Per-entity styles (#263): who is styled, how far, the mask and
    /// albedo passes (ADR 0118, #736).
    style_mask: style_mask::StyleMaskState,
    /// What the composite fogs translucent draws at their own depth with
    /// (#513): the veil's pipelines and whether this frame drew it.
    fog_veil: fog_veil::FogVeilState,
    /// The `style` debug view switched `mask_view` on, so it switches it off.
    mask_view_forced: bool,
    /// Whether the `edges` view switched ASCII on itself (#349).
    ascii_forced: bool,
    /// The sea, water bodies and their refraction grab (ADR 0118, #736).
    water: water::WaterRenderer,
    /// Time in seconds driving wave phases. Set by the player each frame from
    /// the game clock — the same clock scripts see via total_time(), which is
    /// what keeps script-side ocean_height() queries in sync with the GPU.
    ocean_time: f64,
    /// Motion on twos (#405): who is drawn on ticks, what they last showed,
    /// and the clock hosts stamp with [`Self::set_motion_time`].
    motion_hold: crate::motion_hold::MotionHold,
    /// Seconds of game time this frame stepped, for styles whose history
    /// is a rate (ASCII's smoothing, #342): the player sets it from its
    /// clock's `delta_time` (so it follows `--frame-step`), the viewer from
    /// its frame time. Hosts that don't set it get 1/60, which is what a
    /// per-frame weight always meant.
    style_dt: f32,
    /// The boil the last `prepare` took (#739), stamped into the config
    /// `encode_to` draws. `None` until a host prepares a frame.
    frame_boil: Option<flint_core::field_frame::BoilFrame>,
    /// A split view's other side's boil (`prepare_again`), drawn by the
    /// next `encode_again_to` only.
    again_boil: Option<flint_core::field_frame::BoilFrame>,
    // Particles (ADR 0068): their pipeline is in `pipelines`, and what it
    // draws from here, so instances uploaded before an MSAA change still draw.
    particle_buffers: Option<ParticleBuffers>,
    particle_draws: Vec<ParticleDrawCall>,
    /// Texture bind groups keyed by texture-cache name ("" = white).
    particle_texture_bind_groups: HashMap<String, std::sync::Arc<wgpu::BindGroup>>,
    /// Reused CPU staging for the per-frame instance upload.
    particle_upload_scratch: Vec<crate::particles::ParticleInstance>,
    /// Editor/gizmo line overlay, drawn on top regardless of debug mode.
    debug_overlay_draws: Vec<DrawCall>,
    /// Depth-tested script lines for the next frame (ADR 0083), and the
    /// logical-point scale their widths are given in.
    world_lines: Vec<flint_core::world_line::WorldLine>,
    world_line_px_per_point: f32,
    /// Built on the first frame that has lines.
    world_line_pipeline: Option<crate::world_line_pipeline::WorldLinePipeline>,
    /// Main-pass clear colour (linear RGBA).
    clear_color: [f32; 4],
    // 2D sprites
    sprite2d_batches: Vec<crate::sprite2d_pipeline::Sprite2dBatch>,
    /// MSAA's targets and depth resolve (ADR 0058), made the first frame
    /// that draws at the sample count `pipelines` was built with.
    msaa: msaa::MsaaTargets,
    // Post-processing
    postprocess_pipeline: Option<PostProcessPipeline>,
    postprocess_resources: Option<PostProcessResources>,
    /// What's drawn: `authored_postprocess` under the quality caps.
    postprocess_config: PostProcessConfig,
    /// What callers set (`set_post_process_config`): the scene's look, kept
    /// whole so lifting a quality cap brings its effect back.
    authored_postprocess: PostProcessConfig,
    /// A fresh [`next_post_config_generation`] whenever the drawn
    /// configuration may have changed, so a host mirroring it (scripts'
    /// style reads, #372) copies it only then. Unique in the process, so a
    /// rebuilt renderer never repeats an old one's.
    post_config_generation: u64,
    /// The quality settings in force (FlintKart#55, `set_quality`).
    quality: crate::quality::QualitySettings,
    /// Render scale (#122): the HDR chain is this fraction of the surface on
    /// each side, 1 = the surface. `surface_size` is what the last resize
    /// gave; the chain's own size is `postprocess_resources`'.
    render_scale: f32,
    surface_size: (u32, u32),
    /// Below scale 1, the scene's depth at the chain's size, and the pass
    /// that copies it into the caller's surface-sized depth view.
    scaled_depth: Option<std::sync::Arc<crate::render_scale::ScaledDepth>>,
    depth_upscale: Option<crate::render_scale::DepthUpscale>,
    /// The ground fog's map, set by the game (ADR 0106).
    ground_fog: Option<crate::ground_fog::GroundFogGpu>,
    #[allow(dead_code)]
    surface_format: wgpu::TextureFormat,
    // Parallax: camera offset in world units + orthographic viewport height
    camera_offset: [f32; 2],
    ortho_height: f32,
    aspect_ratio: f32,
    /// `ui_text` fonts by what the component named, each uploaded once
    /// (`load_ui_font`); `None` for one that failed, warned about once.
    bitmap_font_cache: HashMap<String, Option<BitmapFont>>,
    /// The scope `bitmap_font_cache` was filled from. A name means another
    /// font in another scene's folder (#312), so a load from a different
    /// scope forgets them all first.
    bitmap_font_scope: Option<flint_core::project::AssetScope>,
    /// Scene directory for resolving relative font/texture paths. A host
    /// that holds the scene's project sets it through
    /// [`set_asset_scope`](Self::set_asset_scope).
    scene_dir: Option<std::path::PathBuf>,
    /// The project and folder styles search from, with the `scene_dir` it
    /// was made for: found once a scene, not once a lookup.
    asset_scope: std::sync::Mutex<Option<AssetScopeFor>>,
    /// The styles this renderer draws with (#742): the built-ins until a
    /// host binds a scene ([`bind_scene`](Self::bind_scene)) or hands it
    /// one ([`set_styles`](Self::set_styles)). Its own, so another renderer
    /// in the process can hold another `glow`.
    styles: crate::stylize::StyleRegistry,
    /// Physical pixels per logical point of the window it draws into: the
    /// OS scale factor. Styles sized in points (ASCII cells, #265) scale by
    /// it. Hosts with a window set it; 1 headless.
    pixels_per_point: f32,
    /// Frames drawn through the post chain, handed to styles as
    /// [`StyleFrame::frame`](crate::stylize::StyleFrame::frame) (#277).
    style_frame_serial: std::sync::atomic::AtomicU64,
    /// Bumped by [`reset_style_history`](Self::reset_style_history).
    style_history_epoch: u64,
    /// Time in seconds, used for grass wind animation. Set by the player before render().
    grass_time: f32,
    /// The comb of woozy grass this frame (#252), from the clock the player set
    /// `grass_time` on. `None`, the default, combs nothing.
    grass_wooze: Option<ShallowWoozeDraw>,
    /// Set when GPU device is lost (e.g. driver crash); skips all rendering
    device_lost: bool,
    /// Per-entity bones, shadow bones, echoes, part tints and softness,
    /// and the skinned draws' bone binds (ADR 0118, #736).
    skinning: skinning::SkinningState,
}

impl SceneRenderer {
    /// A renderer for a window: the context's device, queue, surface format
    /// and size.
    pub fn new(context: &RenderContext, config: RendererConfig) -> Self {
        Self::build(
            &context.device,
            &context.queue,
            context.view_format,
            (context.config.width, context.config.height),
            config,
        )
    }

    /// Create a renderer for headless (offscreen) use with explicit device and format
    pub fn new_headless(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        format: wgpu::TextureFormat,
        width: u32,
        height: u32,
        config: RendererConfig,
    ) -> Self {
        Self::build(device, queue, format, (width, height), config)
    }

    /// The one constructor body (ADR 0118, #736): `surface_format` is what
    /// the composite pass writes, `size` that surface's size in pixels.
    fn build(
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        surface_format: wgpu::TextureFormat,
        size: (u32, u32),
        config: RendererConfig,
    ) -> Self {
        // Scene geometry renders to HDR; the composite pass tonemaps to the
        // surface (a window's, or the headless readback target).
        let scene_format = HDR_FORMAT;
        let sample_count = Self::resolve_sample_count(config.sample_count);

        let layouts = SceneLayouts::new(device);
        // The features before the first pipeline: `ScenePipelines::build`
        // builds theirs too (ADR 0141 section 5)
        let mut features = features::FeatureSet::new(config.features);
        let pipelines = ScenePipelines::build(
            device,
            scene_format,
            sample_count,
            &layouts,
            Present::NEW,
            &mut features,
        );
        let mut draws = DrawList::default();
        if !features.is_empty() {
            draws.set_kinds(features.order.clone(), features.sorts());
        }
        let archetype_visuals = HashMap::new();
        let texture_cache = TextureCache::new(device, queue);

        // Create grid draw call (only for debug/inspection modes)
        let grid_draw = if config.show_grid {
            let grid = create_grid_mesh(40.0, 40, [0.3, 0.3, 0.3, 0.5]);
            Some(Self::create_draw_call(
                device,
                &layouts,
                &grid,
                true,
                TransformUniforms::new(),
                MaterialUniforms::procedural(),
                &texture_cache,
            ))
        } else {
            None
        };

        let shadow_pass = ShadowPass::new(device, DEFAULT_SHADOW_RESOLUTION);

        let lights = lights::LightState::new(device, &layouts, &shadow_pass);

        let water = water::WaterRenderer::new(
            device,
            pipelines.ocean.as_deref(),
            &layouts.transform_bind_group_layout,
        );
        let sky = sky::SkyRenderer::new(device, pipelines.sky.as_deref());
        let particle_buffers = pipelines
            .particle
            .as_ref()
            .map(|p| ParticleBuffers::new(device, p));

        // Create post-processing pipeline and resources
        let postprocess_config = PostProcessConfig::default();
        let postprocess_pipeline = PostProcessPipeline::new(device, queue, surface_format);
        let postprocess_resources = PostProcessResources::new(device, size.0, size.1);

        Self {
            layouts,
            pipelines,
            features,
            shallow_wooze: HashMap::new(),
            archetype_visuals,
            mesh_cache: MeshCache::new(),
            draw_bind_cache: DrawBindCache::default(),
            instancing: instancing::Instancing::default(),
            box_mesh_cache: HashMap::new(),
            extract_frame: 0,
            ray_meshes: HashMap::new(),
            runtime_mesh_generation: 0,
            ray_scene: Arc::default(),
            skinning: Default::default(),
            grid_draw,
            draws,
            debug_state: DebugState::default(),
            wireframe_overlay_draws: Vec::new(),
            normal_arrow_draws: Vec::new(),
            skeleton_overlay_draws: Vec::new(),
            tonemapping_enabled: true,
            lights,
            texture_cache: Some(texture_cache),
            shadow_pass: Some(shadow_pass),
            selected_entity: None,
            entity_children: HashMap::new(),
            selection_outline: None,
            sky,
            terrain: Default::default(),
            camera_frustum: None,
            lod_culled: 0,
            gpu_timer: None,
            gpu_calls_at: crate::gpu_counts::totals(),
            frame_gpu_calls: Default::default(),
            gpu_frames: (0, 0),
            frame_log: None,
            frame_taps: None,
            pass_knobs: None,
            draw_times: Default::default(),
            overdraw: Default::default(),
            views: views::ViewState::new(config.composer),
            style_mask: style_mask::StyleMaskState::new(),
            fog_veil: fog_veil::FogVeilState::default(),
            mask_view_forced: false,
            ascii_forced: false,
            water,
            ocean_time: 0.0,
            motion_hold: Default::default(),
            style_dt: 1.0 / 60.0,
            frame_boil: None,
            again_boil: None,
            // Particles (ADR 0068): no instances until a caller steps a
            // ParticleSystem, so a scene without one draws none.
            particle_buffers,
            particle_draws: Vec::new(),
            particle_texture_bind_groups: HashMap::new(),
            particle_upload_scratch: Vec::new(),
            debug_overlay_draws: Vec::new(),
            world_lines: Vec::new(),
            world_line_px_per_point: 1.0,
            world_line_pipeline: None,
            clear_color: DEFAULT_CLEAR_COLOR,
            sprite2d_batches: Vec::new(),
            msaa: Default::default(),
            postprocess_pipeline: Some(postprocess_pipeline),
            postprocess_resources: Some(postprocess_resources),
            authored_postprocess: postprocess_config.clone(),
            postprocess_config,
            post_config_generation: next_post_config_generation(),
            // The distance levers start at their environment aliases (#1149)
            quality: {
                let lod = LodSettings::from_env();
                crate::quality::QualitySettings {
                    msaa: sample_count,
                    lod_scale: lod.lod_scale,
                    draw_distance_scale: lod.draw_distance_scale,
                    ..Default::default()
                }
            },
            render_scale: 1.0,
            surface_size: size,
            scaled_depth: None,
            depth_upscale: None,
            ground_fog: None,
            surface_format,
            camera_offset: [0.0, 0.0],
            ortho_height: 10.0,
            aspect_ratio: 16.0 / 9.0,
            bitmap_font_cache: HashMap::new(),
            bitmap_font_scope: None,
            scene_dir: None,
            asset_scope: std::sync::Mutex::new(None),
            styles: crate::stylize::StyleRegistry::new(),
            pixels_per_point: 1.0,
            style_frame_serial: std::sync::atomic::AtomicU64::new(0),
            style_history_epoch: 0,
            grass: Default::default(),
            grass_time: 0.0,
            grass_wooze: None,
            device_lost: false,
        }
    }

    /// Load terrain chunks and create GPU resources for terrain rendering.
    #[allow(clippy::too_many_arguments)]
    pub fn load_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: terrain::TerrainSplat<'_>,
        layer_paths: &[String; 4],
        scene_dir: &Path,
    ) {
        let scope = self.asset_scope();
        self.terrain.load_terrain(
            device,
            queue,
            self.pipelines.terrain.as_deref(),
            &mut self.texture_cache,
            &self.layouts.transform_bind_group_layout,
            &scope,
            chunks,
            transform,
            texture_tile,
            metallic,
            roughness,
            splat,
            layer_paths,
            scene_dir,
        );
    }

    /// Reload only the terrain geometry (vertex/index buffers) without rebuilding
    /// the material bind group. Used for brush sculpting where only the mesh changes.
    pub fn reload_terrain_geometry(
        &mut self,
        device: &wgpu::Device,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
    ) {
        self.terrain.reload_terrain_geometry(
            device,
            &self.layouts.transform_bind_group_layout,
            chunks,
            transform,
        );
    }

    /// Load terrain from raw data (heightmap-generated chunks + raw splat RGBA).
    /// Like `load_terrain()` but accepts raw splat data instead of a file path.
    #[allow(clippy::too_many_arguments)]
    pub fn load_terrain_from_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat_data: &[u8],
        splat_res: u32,
        layer_paths: &[String; 4],
        spec_dir: &Path,
    ) {
        self.terrain.load_terrain_from_data(
            device,
            queue,
            self.pipelines.terrain.as_deref(),
            &mut self.texture_cache,
            &self.layouts.transform_bind_group_layout,
            chunks,
            transform,
            texture_tile,
            metallic,
            roughness,
            splat_data,
            splat_res,
            layer_paths,
            spec_dir,
        );
    }

    /// Name the entity the loaded terrain belongs to (#310): a
    /// `style_mask` (or a style's own component) on it, or on an ancestor,
    /// then masks the terrain's chunks like any styled mesh. Hosts call it
    /// beside [`load_terrain`](Self::load_terrain); `None` leaves the
    /// terrain unmasked, as it was before. Public since #1615: the terrain
    /// package builds the terrain (its scene binder, #1623).
    pub fn set_terrain_entity(&mut self, entity: Option<flint_core::EntityId>) {
        self.terrain.entity = entity;
    }

    /// Change the loaded terrain's material at run time (#1698): its
    /// `texture_tile`, `metallic` and `roughness`, written into the
    /// uniform every chunk shares, so the next frame draws them. One
    /// 12-byte write, no new buffer or bind group; nothing with no terrain.
    pub fn set_terrain_material(
        &mut self,
        queue: &wgpu::Queue,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
    ) {
        if let Some(buf) = &self.terrain.material_buffer {
            // texture_tile, metallic, roughness lead TerrainUniforms;
            // the per-frame tonemapping flag at byte 12 is left as it is
            queue.write_buffer_counted(
                buf,
                0,
                bytemuck::cast_slice(&[texture_tile, metallic, roughness]),
            );
        }
    }

    /// Clear terrain draw calls (for scene transitions)
    pub fn clear_terrain(&mut self) {
        self.terrain.clear();
    }

    /// Upload an entity's bone matrices to the GPU.
    ///
    /// Each skinned entity gets its own storage buffer (created on first use),
    /// so several entities instancing the same asset can play different clips.
    /// The asset's shared buffer is also written so code paths that draw the
    /// asset without an entity (previews) keep animating.
    pub fn update_bone_matrices(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: flint_core::EntityId,
        asset_name: &str,
        matrices: &[[[f32; 4]; 4]],
    ) {
        if self.device_lost {
            return;
        }
        self.skinning.update_bone_matrices(
            device,
            queue,
            &mut self.motion_hold,
            &self.mesh_cache,
            entity_id,
            asset_name,
            matrices,
        );
    }

    /// Write part of an entity's own bones, from bone `first`, and nothing else.
    ///
    /// This is [`update_bone_matrices`](Self::update_bone_matrices) for a palette
    /// that changes every frame on many entities (#212): that one writes the
    /// asset's shared buffer too, which forty trees would do forty times to no
    /// effect, since each draws from its own.
    pub fn write_entity_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: flint_core::EntityId,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        if self.device_lost {
            return;
        }
        self.skinning
            .write_entity_bones(device, queue, entity_id, first, matrices);
    }

    /// Give an entity's shadow its own bones, from the shadow pass's next frame,
    /// or write them again.
    pub fn write_entity_shadow_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: flint_core::EntityId,
        matrices: &[[[f32; 4]; 4]],
    ) {
        if self.device_lost {
            return;
        }
        self.skinning
            .write_entity_shadow_bones(device, queue, entity_id, matrices);
    }

    /// Write part of the bones of echo `echo` of a skinned entity, from bone
    /// `first`, and say how opaque it draws. Writing an echo is what makes it
    /// exist. It then draws from the next extraction, after everything opaque,
    /// in the entity's own colours and with no depth write, in `echo` order. An
    /// entity that's never written one pays nothing.
    ///
    /// Write the whole palette first: until then its bones are zero, which puts
    /// it nowhere.
    #[allow(clippy::too_many_arguments)]
    pub fn write_entity_echo_bones(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        entity_id: flint_core::EntityId,
        echo: usize,
        opacity: f32,
        first: usize,
        matrices: &[[[f32; 4]; 4]],
    ) {
        if self.device_lost {
            return;
        }
        self.skinning.write_entity_echo_bones(
            self.pipelines
                .skinned
                .as_deref()
                .map(|p| &p.bone_bind_group_layout),
            device,
            queue,
            entity_id,
            echo,
            opacity,
            first,
            matrices,
        );
    }

    /// Stop drawing an entity's echoes from `count` on. Their buffers stay, ready
    /// for the next write, so a slider sweeping a count allocates nothing on its
    /// way back up: an opacity of 0 is what leaves one out at extraction.
    pub fn set_entity_echo_count(&mut self, entity_id: flint_core::EntityId, count: usize) {
        self.skinning.set_entity_echo_count(entity_id, count);
    }

    /// How an entity's echoes meet what's behind them: over it at their
    /// opacity (`false`, the default), or `lighten`, the brighter of the two,
    /// so an echo can only add light and never darken the form it's behind.
    pub fn set_entity_echo_lighten(&mut self, entity_id: flint_core::EntityId, lighten: bool) {
        self.skinning.set_entity_echo_lighten(entity_id, lighten);
    }

    /// Multiply the vertex colour of one part of an entity's skinned mesh by
    /// `tint`. Materials are shared by content, so a few distinct tints cost a
    /// few materials, however many entities use them: keep them few.
    pub fn set_entity_part_tint(
        &mut self,
        entity_id: flint_core::EntityId,
        part: usize,
        tint: [f32; 3],
    ) {
        self.skinning.set_entity_part_tint(entity_id, part, tint);
    }

    /// How soft one part of an entity's skinned mesh is at its silhouette
    /// (#582), 0 to 1: above 0 its alpha falls where the surface turns away
    /// from the eye, so the outline feathers, and the part draws translucent,
    /// after everything opaque; its echoes feather with it. 0 is a hard edge,
    /// drawn exactly as with no softness at all. Shared by content like a
    /// tint, so a few distinct values cost a few materials.
    pub fn set_entity_part_softness(
        &mut self,
        entity_id: flint_core::EntityId,
        part: usize,
        softness: f32,
    ) {
        self.skinning
            .set_entity_part_softness(entity_id, part, softness);
    }

    /// This frame's game time, for motion held on twos (#405): call it each
    /// frame before uploading bones and before `update_from_world`, with the
    /// clock the post time follows (the player's `total_time`, a capture's
    /// moment), so poses and a style's `boil` turn on the same frames. A
    /// renderer never stamped holds nothing: every pose is live.
    pub fn set_motion_time(&mut self, seconds: f64) {
        self.motion_hold.set_time(seconds);
    }

    /// Whether anything is drawn on ticks this frame (#405).
    pub fn motion_held(&self) -> bool {
        self.motion_hold.any()
    }

    /// Let `entity`'s next pose and position through a hold now, and hold
    /// those (#871): what an editor calls when it changed the pose by hand
    /// (a layer weight, a posed bone) rather than by time, so the change
    /// shows within the tick, paused or not.
    pub fn release_motion_hold(&mut self, entity: flint_core::EntityId) {
        self.motion_hold.release(entity);
    }

    /// Drop per-entity bone buffers (call when a scene is unloaded).
    pub fn clear_entity_bone_buffers(&mut self) {
        self.motion_hold.clear();
        self.skinning.clear();
    }

    /// Enable or disable shadow mapping
    pub fn set_shadows(&mut self, enabled: bool) {
        if let Some(sp) = &mut self.shadow_pass {
            sp.enabled = enabled;
        }
    }

    /// Recreate the shadow pass with a different resolution
    pub fn set_shadow_resolution(&mut self, device: &wgpu::Device, resolution: u32) {
        let was_enabled = self.shadow_pass.as_ref().map_or(false, |sp| sp.enabled);
        let mut shadow_pass = ShadowPass::new(device, resolution);
        shadow_pass.enabled = was_enabled;
        if let Some(old) = &self.shadow_pass {
            shadow_pass.set_cascades(old.cascades());
            shadow_pass.set_distance(old.distance());
        }

        // Recreate light bind group with new shadow pass resources
        self.lights.rebind(device, &self.layouts, &shadow_pass);
        self.shadow_pass = Some(shadow_pass);
    }

    /// Draw no skybox until the next [`load_skybox`](Self::load_skybox): a
    /// scene that names none starts without the last scene's (#723).
    pub fn clear_skybox(&mut self) {
        self.sky.clear_skybox();
    }

    /// Whether a skybox is loaded and will be drawn.
    pub fn has_skybox(&self) -> bool {
        self.sky.has_skybox()
    }

    /// Load an equirectangular panorama image as a skybox
    pub fn load_skybox(&mut self, device: &wgpu::Device, queue: &wgpu::Queue, path: &Path) {
        self.sky
            .load_skybox(device, queue, self.pipelines.skybox.as_deref(), path);
    }

    pub fn toggle_shadows(&mut self) -> bool {
        if let Some(sp) = &mut self.shadow_pass {
            sp.enabled = !sp.enabled;
            sp.enabled
        } else {
            false
        }
    }

    /// Whether shadow rendering is currently enabled
    pub fn shadows_enabled(&self) -> bool {
        self.shadow_pass.as_ref().is_some_and(|sp| sp.enabled)
    }

    /// The scene's `[environment] shadows` (#627). False keeps the shadow
    /// pass from drawing at all, over the quality tier and F4,
    /// which keep their own setting for the next scene.
    pub fn set_scene_shadows(&mut self, on: bool) {
        self.lights.set_scene_shadows(on);
    }

    /// The scene's `[environment] default_lights` (#627). False lights a
    /// scene with no light entities by its ambient alone (and emission),
    /// instead of the built-in key and fill. Takes effect at the next
    /// `update_from_world`.
    pub fn set_default_lights(&mut self, on: bool) {
        self.lights.set_default_lights(on);
    }

    /// Whether this frame draws the shadow cascades (#627): shadows are on,
    /// the scene allows them, and its strongest directional light gives
    /// light or god rays. A sun of intensity 0 contributes nothing the
    /// maps could darken, so its pass is skipped and every caster with it.
    pub fn shadows_drawn(&self) -> bool {
        self.shadows_enabled() && self.lights.scene_shadows() && self.lights.sun_casts()
    }

    /// Whether this frame draws a spot light's shadow map (#504): shadows
    /// are on, the scene allows them, and a spot with `cast_shadows = true`
    /// that gives light is among the spots the camera's frame uploaded.
    /// Known once the frame's lights are uploaded (in `encode_to`); before
    /// that, last frame's answer.
    pub fn spot_shadow_drawn(&self) -> bool {
        self.shadows_enabled() && self.lights.scene_shadows() && self.lights.shadow_spot().is_some()
    }

    /// Whether this frame draws a point light's cube shadow map (#1112), as
    /// [`Self::spot_shadow_drawn`] says for the spot's: a point light with
    /// `cast_shadows = true` that gives light is among those uploaded.
    pub fn point_shadow_drawn(&self) -> bool {
        self.shadows_enabled()
            && self.lights.scene_shadows()
            && self.lights.shadow_point().is_some()
    }

    /// The shadow map layers this frame draws: the cascades if a sun casts,
    /// the spot's if a spot does, the point's if a point light does.
    pub fn shadow_layers_drawn(&self) -> u32 {
        let cascades = match &self.shadow_pass {
            Some(sp) if self.shadows_drawn() => sp.cascades() as u32,
            _ => 0,
        };
        let spot = (self.shadow_pass.is_some() && self.spot_shadow_drawn()) as u32;
        let point = (self.shadow_pass.is_some() && self.point_shadow_drawn()) as u32;
        cascades + spot + point
    }

    /// The views the shadow layers are drawn through this frame: one a
    /// layer, but six for a point light's cube, each a draw of its casters.
    pub(crate) fn shadow_views_drawn(&self) -> u32 {
        let point = (self.shadow_pass.is_some() && self.point_shadow_drawn()) as u32;
        self.shadow_layers_drawn() + 5 * point
    }

    /// Current shadow map resolution per cascade
    pub fn shadow_resolution(&self) -> u32 {
        self.shadow_pass
            .as_ref()
            .map_or(crate::shadow::DEFAULT_SHADOW_RESOLUTION, |sp| sp.resolution)
    }

    // ── Slim update_from_world: dispatch loop calling extraction helpers ──

    /// Update meshes from the world state
    pub(crate) fn update_from_world(&mut self, world: &FlintWorld, device: &wgpu::Device) {
        flint_core::scope!("update_from_world");
        if self.device_lost {
            return;
        }
        self.draws.clear_extracted();
        self.draws
            .sync_terrain(self.terrain.draws.len(), self.terrain.entity);
        self.sprite2d_batches.clear();
        self.wireframe_overlay_draws.clear();
        self.normal_arrow_draws.clear();
        self.extract_frame = self.extract_frame.wrapping_add(1);

        // The hierarchy, for the selection outline's subtree (#602)
        self.entity_children.clear();
        {
            flint_core::scope!("extract::hierarchy");
            for entity in world.all_entities() {
                if let Some(parent) = world.get_parent(entity.id) {
                    self.entity_children
                        .entry(parent)
                        .or_default()
                        .push(entity.id);
                }
            }
        }

        {
            flint_core::scope!("extract::style_mask");
            self.sync_debug_styles();
            // Ids for every styled entity: they say which styles are on for
            // entities alone (#266) as well as what the mask holds (#263)
            if self.postprocess_resources.is_some() && self.postprocess_config.enabled {
                self.style_mask
                    .resolve(world, &self.styles, &self.postprocess_config);
            } else {
                self.style_mask.clear();
            }
        }

        // Who is drawn on ticks this frame (#405): empty, and unwalked, in a
        // scene with no motion_hold and no whole-frame rate. Before the
        // lights, which a held entity carries on its ticks too (#873)
        {
            flint_core::scope!("extract::motion_hold");
            self.motion_hold.set_rates(crate::motion_hold::held_rates(
                world,
                self.postprocess_config.motion_hold,
            ));
            if self.motion_hold.any() {
                // Bones went up before the rates were known: a hold that starts
                // this frame keeps what they show
                for id in self.skinning.bone_buffers.keys() {
                    self.motion_hold.bones_shown(*id);
                }
                // A prop's own strokes (#544, pencil's `grid = "local"`)
                // ride the matrix it is drawn with, the held one
                let hold = &mut self.motion_hold;
                self.style_mask
                    .ids
                    .hold_local_frames(|root, live| hold.matrix(root, live));
            }
        }

        // Extract lights from scene entities
        {
            flint_core::scope!("extract::lights");
            self.lights.extract(world, &mut self.motion_hold);
        }

        // Extract ocean params (regenerates the wave spectrum only on change)
        {
            flint_core::scope!("extract::water");
            self.water
                .extract_ocean(world, self.pipelines.ocean.is_some());
            self.water.extract_contact(world, self.ocean_time);
            self.water
                .extract_bodies(world, device, self.pipelines.ocean.as_deref());
            if self.water_active() {
                // Ocean always binds group 3; make sure the placeholder exists
                // even on paths where the grab pass never runs.
                self.water
                    .ensure_grab_dummy(device, self.pipelines.ocean.as_deref());
            }
        }

        // Extract procedural sky params (+ optional ambient override)
        {
            flint_core::scope!("extract::sky");
            self.sky.extract(
                world,
                self.pipelines.sky.is_some(),
                &mut self.lights.uniforms,
            );
        }

        let need_overlay = self.debug_state.mode == DebugMode::WireframeOverlay
            || self.debug_state.mode == DebugMode::WireframeOnly;
        let need_normals = self.debug_state.show_normals;
        let arrow_length = self.debug_state.normal_arrow_length;

        // Collect sprite2d instances for batching (texture_name, layer, instance data)
        let mut sprite2d_collected: Vec<(String, i32, Sprite2dInstanceGpu)> = Vec::new();

        // Temporarily take texture_cache to avoid borrow conflicts
        let tex_cache = self.texture_cache.take();
        let tex_cache_ref = tex_cache.as_ref().unwrap();

        // The ray targets, placed afresh (ADR 0105).
        let mut ray_scene = flint_geometry::ray_mesh::RayScene::new();

        // What `visibility { visible = false }` hides, descendants included
        // (#628): empty and unwalked in a scene that never hides anything.
        let hidden = world.hidden_entities();

        {
            // One scope for the walk, never one an entity (#1096)
            flint_core::scope!("extract::entities", world.entity_count());
            for entity in world.all_entities() {
                if hidden.contains(&entity.id) {
                    continue;
                }
                let visual = entity
                    .archetype
                    .as_deref()
                    .and_then(|archetype| self.archetype_visuals.get(archetype))
                    .copied()
                    .unwrap_or_default();

                let model_matrix = world
                    .get_world_matrix(entity.id)
                    .unwrap_or_else(|| Transform::default().to_matrix());
                // Held on twos (#405): where it was drawn when its tick began
                let model_matrix = self.motion_hold.matrix(entity.id, model_matrix);
                let world_pos = [model_matrix[3][0], model_matrix[3][1], model_matrix[3][2]];

                // Check if entity has a model component
                let model_asset = world
                    .view(entity.id, comp::MODEL)
                    .opt_str("asset")
                    .map(String::from);

                if let Some(asset_name) = &model_asset {
                    if let Some(mesh) = self.ray_meshes.get(asset_name) {
                        ray_scene.add(entity.id, mesh.clone(), model_matrix);
                    }

                    // Check for skinned meshes first
                    if self.extract_skinned_entity(
                        device,
                        tex_cache_ref,
                        world,
                        entity.id,
                        asset_name,
                        model_matrix,
                        need_overlay,
                    ) {
                        continue;
                    }

                    // Check for standard (non-skinned) model
                    if self.extract_model_entity(
                        device,
                        tex_cache_ref,
                        world,
                        entity.id,
                        asset_name,
                        model_matrix,
                        need_overlay,
                        need_normals,
                        arrow_length,
                    ) {
                        continue;
                    }
                }

                // Check for sprite component — render as billboard or 2D sprite
                let sprite = world.view(entity.id, comp::SPRITE);
                if sprite.exists() {
                    self.extract_sprite_entity(
                        device,
                        tex_cache_ref,
                        world,
                        entity.id,
                        &sprite,
                        world_pos,
                        &mut sprite2d_collected,
                    );
                    continue;
                }

                // Standalone ui_text: entities with ui_text but no sprite
                if self.extract_ui_text_entity(
                    tex_cache_ref,
                    world,
                    entity.id,
                    world_pos,
                    &mut sprite2d_collected,
                ) {
                    continue;
                }

                // Only draw fallback geometry for entities that explicitly have bounds
                if let Some(components) = world.get_components(entity.id) {
                    let has_bounds = components.get(comp::BOUNDS).is_some();
                    if !has_bounds {
                        continue;
                    }
                }

                // Fall back to procedural bounds geometry
                self.extract_bounds_entity(
                    device,
                    tex_cache_ref,
                    world,
                    entity.id,
                    &visual,
                    model_matrix,
                    need_overlay,
                    need_normals,
                    arrow_length,
                );
            }
        }

        // Sort & batch sprite2d instances
        {
            flint_core::scope!("extract::sprite2d", sprite2d_collected.len());
            self.batch_sprite2d_instances(device, tex_cache_ref, sprite2d_collected);
        }

        {
            flint_core::scope!("extract::shallow_wooze");
            self.apply_shallow_wooze(device);
        }

        // The opaque statics that share a mesh and a material, as batches
        // (#1824), after shallow wooze has marked its own; their pipelines
        // the first frame a scene has one
        let selected = self.selection_set();
        let styled = &self.style_mask.by_entity;
        self.instancing.group(&mut self.draws, |id| {
            styled.contains_key(&id) || selected.contains(&id)
        });
        if self.instancing.any() {
            self.pipelines.ensure_instanced(device, &self.layouts);
            if let Some(sp) = &mut self.shadow_pass {
                sp.ensure_instanced(device);
            }
        }

        // A debug view of a terrain (#1692): its pipelines and, for the two
        // wireframes, each chunk shape's edges, made the first frame one draws
        if !self.terrain.draws.is_empty() && (need_overlay || self.debug_state.mode.as_u32() != 0) {
            self.pipelines.ensure_terrain_debug(device);
            if need_overlay {
                self.terrain.ensure_wires(device);
            }
        }

        // Drop cached resources nothing used this frame (despawned entities,
        // entities that changed shape/model).
        flint_core::scope!("extract::retire_caches");
        let frame = self.extract_frame;
        self.draw_bind_cache.retain_frame(frame);
        self.skinning.bone_binds.retain(|_, b| b.touched == frame);
        self.ray_scene = Arc::new(ray_scene);

        // Who each draw is, for a GPU debugger's draw markers (#1083)
        if crate::gpu_labels::draws() {
            self.draws.name_entities(|id| world.get_name(id));
        }

        // Put texture cache back
        self.texture_cache = tex_cache;
    }

    // ── Water (WaterRenderer, ADR 0118) ──

    /// Whether any water draws this frame: the sea, or a body.
    pub(crate) fn water_active(&self) -> bool {
        self.water.any_active(self.pipelines.ocean.is_some())
    }

    /// Draw water on a game's own mesh (ADR 0094): a lake at its level, a
    /// river down a valley. It shades as the sea does, with the body's own
    /// tint, wave scale and flow, and the sea's (or the default ocean's)
    /// foam, refraction and reflection. Replaces any body set with this
    /// `id`. Errs when the mesh's indices are bad or it has no triangles.
    pub fn set_water_body(
        &mut self,
        device: &wgpu::Device,
        id: &str,
        mesh: &crate::water_body::WaterBodyMesh,
        look: crate::water_body::WaterBodyLook,
    ) -> Result<(), String> {
        self.water
            .set_body(device, self.pipelines.ocean.as_deref(), id, mesh, look)
    }

    /// Change a body's look and keep its mesh. Returns whether it existed.
    pub fn set_water_body_look(
        &mut self,
        id: &str,
        look: crate::water_body::WaterBodyLook,
    ) -> bool {
        self.water.set_body_look(id, look)
    }

    /// Remove the body set with `id`. Returns whether it existed.
    pub fn remove_water_body(&mut self, id: &str) -> bool {
        self.water.remove_body(id)
    }

    /// Remove every body a game set (the scene's own stay).
    pub fn clear_water_bodies(&mut self) {
        self.water.clear_bodies();
    }

    /// Lay a ground fog on the floors of `fog`'s map (ADR 0106), replacing
    /// any set: a fog with a floor of its own under each texel, so a mist
    /// can fill hollows at many heights. How it looks (its density, colour,
    /// falloff and steps) is the post-process config's `ground_fog_*`, and
    /// it shows only while `ground_fog_density` is over 0. Errs when the
    /// map is bad, and keeps what was set; a map with no fog on it clears it.
    pub fn set_ground_fog(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        fog: &crate::ground_fog::GroundFog,
    ) -> Result<(), String> {
        self.ground_fog = crate::ground_fog::GroundFogGpu::new(device, queue, fog)?;
        Ok(())
    }

    /// Remove the ground fog. Returns whether one was set.
    pub fn clear_ground_fog(&mut self) -> bool {
        self.ground_fog.take().is_some()
    }

    /// Whether a ground fog is set (with fog somewhere on its map).
    pub fn has_ground_fog(&self) -> bool {
        self.ground_fog.is_some()
    }

    // ── Lighting levers (LightState, ADR 0118) ──

    /// Override the hemisphere ambient colors (linear RGB). Scenes set this
    /// via `[environment] ambient_sky / ambient_ground`; when never called,
    /// the built-in default ambient is byte-identical to prior behavior.
    pub fn set_ambient(&mut self, sky: [f32; 3], ground: [f32; 3]) {
        self.lights.set_ambient(sky, ground);
    }

    /// Clear any scene-authored ambient override, restoring the built-in
    /// default (needed on scene transitions so an old scene's ambient never
    /// leaks into a scene that doesn't author one).
    pub fn reset_ambient(&mut self) {
        self.lights.reset_ambient();
    }

    /// Soften the diffuse terminator (0 = physically sharp / legacy shading).
    /// Scenes set this via `[environment] diffuse_wrap`.
    pub fn set_diffuse_wrap(&mut self, wrap: f32) {
        self.lights.set_diffuse_wrap(wrap);
    }

    /// Blend the diffuse term from Lambert toward the Fujii Oren-Nayar
    /// approximation (0 = exact legacy shading, 1 = full Oren-Nayar; sigma
    /// comes from material roughness). Scenes set this via
    /// `[environment] oren_nayar` (ADR 0048).
    pub fn set_oren_nayar(&mut self, blend: f32) {
        self.lights.set_oren_nayar(blend);
    }

    /// Tinted Charlie-sheen rim: `color` is a linear RGB tint, `strength`
    /// 0..~0.3 (0 = exact legacy shading). Scenes set this via
    /// `[environment] sheen_color / sheen_strength` (ADR 0048).
    pub fn set_sheen(&mut self, color: [f32; 3], strength: f32) {
        self.lights.set_sheen(color, strength);
    }

    /// Snapshot of the current lighting-lever state (overrides if set, else
    /// the built-in neutral defaults). Read by the render debug panel.
    pub fn lighting_levers(&self) -> LightingLevers {
        self.lights.levers()
    }
}

#[cfg(test)]
mod tests;
