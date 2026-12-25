//! The terrain package's render half (ADR 0141, #1740): the terrain's
//! pipeline, shader and draw kind, which flint-render held until this move.
//! Behind the crate's `render` feature, which its `player` and `cli` parts
//! turn on, so a game with `terrain = false` links no terrain pipeline and
//! its renderer names none.
//!
//! [`TerrainFeature`] is a `RenderFeature` with one draw kind, `Terrain` at
//! `Ground(10)`: the rank the core's terrain layer had, first in the scene
//! pass and before the grass, so the pass's order and every pixel are what
//! they were. Its items are one a chunk, in chunk order (`Sort::Kept`),
//! culled by their bounds (`Cull::Bounds`, the frustum test each pass made
//! of a chunk), cast and masked as meshes (`Redraw::AsMesh`: the core's
//! shadow, style mask and selection passes draw a chunk's `MeshRef` through
//! their own pipelines, as they drew the chunk), styled and selectable, and
//! draw their own lines in the wireframe views (`Lines::Own`, #1692).
//!
//! It has no input: the scene binds it ([`crate::scene::bind_terrain`], the
//! package's scene binder), and the package's own parts reach it with
//! `renderer.feature_mut::<TerrainFeature>()` (its material at run time, the
//! terrain editor's uploads). It binds the core's groups 0 (a chunk's
//! transform) and 2 (the lights) and its own group 1 (the material).

mod chunk_buffers;
mod chunks;
pub mod impostor;
mod pipeline;
mod tracks;

pub use chunks::TerrainSplat;
pub use pipeline::{
    source, tracked_debug_source, tracked_source, TerrainFrameFlags, TerrainLayerUniforms,
    TerrainUniforms, LAYER_NORMAL, LAYER_TRIPLANAR,
};
pub use tracks::{TrackSync, TrackUniforms, COLS as TRACK_ATLAS_COLS};

use crate::components as comp;
use crate::terrain::LayerSurface;
use chunks::{Take, TerrainRenderer, TextureNames};
use flint_core::project::AssetScope;
use flint_core::{EntityId, Transform};
use flint_ecs::FlintWorld;
use flint_geometry::terrain_chunk::TerrainChunk;
use flint_render::feature::*;
use flint_render::gpu_counts::CountedQueue;
use flint_render::{DebugMode, TextureCache};
use pipeline::{
    TerrainDebugPipelines, TerrainDrawCall, TerrainPipeline, TrackedDebugPipelines,
    TrackedPipelines,
};
use std::path::Path;
use std::sync::Arc;

/// Its one kind.
const CHUNK: KindId = KindId(0);

static KINDS: [KindAnswers; 1] = [KindAnswers {
    // The core's terrain layer's name, so a GPU debugger's group reads as it did
    name: "Terrain",
    // The core's terrain layer's rank (ADR 0141 section 2): first, before
    // the grass (20)
    band: Band::Ground(10),
    // Chunk order: they write depth, so the order is the GPU's alone
    sort: Sort::Kept,
    cull: Cull::Bounds,
    blend: Blends::Opaque,
    shadow: Redraw::AsMesh,
    geometry: Redraw::AsMesh,
    albedo: false,
    coverage: Coverage::None,
    styled: true,
    selectable: true,
    // The core never drifted a chunk (#215 is a mesh's)
    wooze: false,
    wireframe: Lines::Own,
}];

/// The terrain's render feature: the bound terrains' chunks and materials,
/// and the pipelines they draw through. A scene's every terrain (#1888: a
/// range's tiles side by side), each with its own material and maps.
#[derive(Default)]
pub struct TerrainFeature {
    /// The lit pipeline, at the scene's sample count.
    pipeline: Option<Arc<TerrainPipeline>>,
    /// The debug views' pipelines (#1692): built the first frame a debug
    /// view meets a terrain, and again at each MSAA change after.
    debug: Option<Arc<TerrainDebugPipelines>>,
    /// The lit pipeline of a layered terrain (#1823, `fs_layered`): built
    /// the first frame one draws, and again at each MSAA change after, so
    /// a scene of plain terrain never compiles it.
    layered: Option<Arc<wgpu::RenderPipeline>>,
    /// The scene's transform layout, a chunk's group 0, kept from
    /// `build_pipelines` for the loads that come after it.
    transform_layout: Option<wgpu::BindGroupLayout>,
    /// The splat maps and the layers, its own cache (the renderer's
    /// held them until #1740), each terrain's under its own names.
    textures: Option<TextureCache>,
    /// The loaded terrains, in the order they were put.
    terrains: Vec<TerrainRenderer>,
    /// Terrains being uploaded a share a frame (#1889, a streamed tile):
    /// drawn nowhere until [`commit`](Self::commit) puts each among the
    /// rest, whole.
    staging: Vec<TerrainRenderer>,
    /// Each streamed tile's stand-in (#1893, [`crate::stand_in`]): one
    /// coarse mesh a tile, drawn while that entity has no terrain in
    /// `terrains`, so a range out of reach is still the range.
    stand_ins: Vec<TerrainRenderer>,
    /// The layer textures and normal maps loaded for the scene, by file
    /// (#1889): what a staged terrain takes its layers from.
    kept: chunks::KeptLayers,
    /// Terrains named so far: the next one's texture names (#1888's `#n`),
    /// never two terrains' at once however they come and go.
    named: u32,
    /// Distance LOD for the next terrain put or loaded (#1822).
    lod_distance: f32,
    /// Whether the next terrain put is a far ring (#1890, `set_far`).
    far: bool,
    /// What the scene's far rings stand round (#1945, `keep_rim`): the
    /// bind's, which a ring rebuilt in play stands round again.
    rim: Option<crate::far::Rim>,
    /// The debug view this camera draws in, from `camera`.
    view: DebugMode,
    /// The queue the last put, stage or load wrote through, kept for the
    /// calls that are handed none: a staged tile's chunks and the editor's
    /// geometry write their vertices through it (#1948).
    queue: Option<wgpu::Queue>,
    /// The tracks in the snow (#1987): the atlas and the page tables, made
    /// by the first [`sync_tracks`](Self::sync_tracks).
    tracks: Option<tracks::TrackGpu>,
    /// The tracked lit pipelines (#1987): built the first frame a terrain
    /// with tracks over it draws, and again at each MSAA change after.
    tracked: Option<Arc<TrackedPipelines>>,
    /// The tracked debug views' pipelines (#2273): built the first frame a
    /// debug view meets a terrain with tracks over it, and again at each
    /// MSAA change after.
    tracked_debug: Option<Arc<TrackedDebugPipelines>>,
}

impl TerrainFeature {
    /// A feature with nothing built yet: what the package's maker makes.
    pub fn new() -> Self {
        Self::default()
    }

    /// The maker the package registers (`Registry::render_feature`).
    pub fn make(_: &FeatureCx) -> Box<dyn RenderFeature> {
        Box::new(Self::new())
    }

    /// Put `entity`'s terrain: `chunks` placed by `transform`, with their
    /// material: the splat map (a file the project's search finds from
    /// `scene_dir`, or the pixels a recipe's bake made), the four layers
    /// and their surfaces (#1823: normal maps, roughness, triplanar).
    /// Replaces the one `entity` put before, else is drawn beside the
    /// terrains loaded (#1888). `beside` says which of its edges another
    /// tile of its range lies beyond (`RangeTile::neighbours`; 0 for a
    /// terrain of its own): with distance LOD its chunks hang skirts there.
    /// Nothing before the renderer built its pipelines.
    #[allow(clippy::too_many_arguments)]
    pub fn put(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scope: &AssetScope,
        entity: EntityId,
        chunks: &[TerrainChunk],
        beside: u8,
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: TerrainSplat<'_>,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        scene_dir: &Path,
    ) {
        self.queue = Some(queue.clone());
        let (Some(tp), Some(layout)) = (&self.pipeline, &self.transform_layout) else {
            return;
        };
        let tc = self
            .textures
            .get_or_insert_with(|| TextureCache::new(device, queue));
        let at = match self.terrains.iter().position(|t| t.entity == Some(entity)) {
            Some(at) => at,
            None => {
                self.terrains.push(TerrainRenderer {
                    names: TextureNames::of(self.named),
                    ..Default::default()
                });
                self.named += 1;
                self.terrains.len() - 1
            }
        };
        let terrain = &mut self.terrains[at];
        terrain.lod_distance = self.lod_distance;
        terrain.beside = beside;
        terrain.far = std::mem::take(&mut self.far);
        terrain.load_terrain(
            device,
            queue,
            tp,
            tc,
            layout,
            scope,
            chunks,
            transform,
            texture_tile,
            metallic,
            roughness,
            splat,
            layer_paths,
            surfaces,
            scene_dir,
            // Its layers shared with the range's other tiles (#1924) and
            // kept for the tiles that stream in after (#1889)
            Some(&mut self.kept),
        );
        // A style_mask on the terrain entity masks its chunks (#310)
        terrain.entity = Some(entity);
    }

    /// Begin `entity`'s terrain where nothing draws it yet (#1889: a tile
    /// streaming in): its material now (as [`put`](Self::put) makes it, its
    /// layers and normal maps taken from the ones the scene already loaded
    /// from the same files, so no image is decoded on the frame), its
    /// chunks a share at a time by [`stage_chunks`](Self::stage_chunks),
    /// and the whole drawn from the frame [`commit`](Self::commit) puts it.
    /// `chunks` is its whole grid (the chunks to come), `lod_distance` its
    /// distance LOD. Staging it again starts it over. `false` before the
    /// renderer built its pipelines.
    #[allow(clippy::too_many_arguments)]
    pub fn stage(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scope: &AssetScope,
        entity: EntityId,
        chunks: &[TerrainChunk],
        beside: u8,
        lod_distance: f32,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: TerrainSplat<'_>,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        scene_dir: &Path,
    ) -> bool {
        self.queue = Some(queue.clone());
        let Some(tp) = &self.pipeline else {
            return false;
        };
        let tc = self
            .textures
            .get_or_insert_with(|| TextureCache::new(device, queue));
        if let Some(at) = self.staging.iter().position(|t| t.entity == Some(entity)) {
            let old = self.staging.remove(at);
            for name in old.names.all() {
                tc.remove_texture(name);
            }
        }
        let mut terrain = TerrainRenderer {
            names: TextureNames::of(self.named),
            entity: Some(entity),
            beside,
            lod_distance: if lod_distance.is_finite() {
                lod_distance.max(0.0)
            } else {
                0.0
            },
            ..Default::default()
        };
        self.named += 1;
        terrain.load_material(
            device,
            queue,
            tp,
            tc,
            scope,
            texture_tile,
            metallic,
            roughness,
            splat,
            layer_paths,
            surfaces,
            scene_dir,
            Some(&mut self.kept),
            Take::Kept,
        );
        terrain.total_chunks = chunks.len() as u32;
        terrain.begin_chunks(device, chunks);
        self.staging.push(terrain);
        true
    }

    /// Upload `entity`'s staged chunks from `from` on (each with its levels,
    /// made already, when it draws distance LOD), placed by `transform`,
    /// until `budget_ms` has passed (`None`: all of them; one at least).
    /// Each chunk (and its levels) is handed to `spent` once it is up, its
    /// slot left empty: a tile's are tens of MB, whose frees stall every
    /// thread (#1889), so the caller frees them where and when it likes.
    /// The next chunk's index is returned: `chunks.len()` once every one is
    /// up. `from` for an entity not staged.
    #[allow(clippy::too_many_arguments)]
    pub fn stage_chunks(
        &mut self,
        device: &wgpu::Device,
        entity: EntityId,
        chunks: &mut [TerrainChunk],
        mut levels: Option<&mut [crate::chunk::ChunkLevels]>,
        transform: &Transform,
        from: usize,
        budget_ms: Option<f64>,
        spent: &mut dyn FnMut(TerrainChunk, Option<crate::chunk::ChunkLevels>),
    ) -> usize {
        let (Some(layout), Some(queue), Some(terrain)) = (
            &self.transform_layout,
            &self.queue,
            self.staging.iter_mut().find(|t| t.entity == Some(entity)),
        ) else {
            return from;
        };
        let start = web_time::Instant::now();
        let mut next = from;
        while next < chunks.len() {
            let level = levels.as_deref_mut().and_then(|l| l.get_mut(next));
            terrain.upload_chunk(
                device,
                queue,
                layout,
                &chunks[next],
                level.as_deref(),
                transform,
            );
            // Up: the GPU's now, and the caller's to free
            let chunk = &mut chunks[next];
            let empty = TerrainChunk {
                grid_pos: chunk.grid_pos,
                positions: Vec::new(),
                normals: Vec::new(),
                uvs: Vec::new(),
                indices: Vec::new(),
                aabb_min: chunk.aabb_min,
                aabb_max: chunk.aabb_max,
                skirts: Vec::new(),
            };
            spent(std::mem::replace(chunk, empty), level.map(std::mem::take));
            next += 1;
            if budget_ms.is_some_and(|b| start.elapsed().as_secs_f64() * 1000.0 >= b) {
                break;
            }
        }
        next
    }

    /// `entity`'s staged terrain drawn from the next frame on, in place of
    /// the one it drew before (whose maps go), else beside the others.
    /// `false` when none is staged.
    pub fn commit(&mut self, entity: EntityId) -> bool {
        let Some(at) = self.staging.iter().position(|t| t.entity == Some(entity)) else {
            return false;
        };
        let mut terrain = self.staging.remove(at);
        terrain.end_chunks();
        match self.terrains.iter().position(|t| t.entity == Some(entity)) {
            Some(old) => {
                let old = std::mem::replace(&mut self.terrains[old], terrain);
                self.forget_maps(&old);
            }
            None => self.terrains.push(terrain),
        }
        true
    }

    /// `entity`'s terrain gone (#1889: a tile past its unload radius), drawn
    /// or staged, with its own maps; the layers kept for the scene stay.
    /// `false` when it had none.
    pub fn remove(&mut self, entity: EntityId) -> bool {
        let mut gone = Vec::new();
        for list in [&mut self.terrains, &mut self.staging] {
            if let Some(at) = list.iter().position(|t| t.entity == Some(entity)) {
                gone.push(list.remove(at));
            }
        }
        for terrain in &gone {
            self.forget_maps(terrain);
        }
        !gone.is_empty()
    }

    /// Whether `entity` has a terrain drawn.
    pub fn has(&self, entity: EntityId) -> bool {
        self.terrains.iter().any(|t| t.entity == Some(entity))
    }

    /// Put `entity`'s stand-in (#1893): `chunk` (a tile's
    /// [`stand_in`](crate::stand_in::stand_in), one draw) placed by
    /// `transform`, with the material its tile has. It is drawn whenever
    /// `entity` has no terrain of its own ([`has`](Self::has)): before its
    /// tile streams in, and again after it streams out. Its layers and
    /// normal maps are the ones the scene loaded from the same files, when
    /// it has. Replaces the stand-in `entity` had. Nothing before the
    /// renderer built its pipelines.
    #[allow(clippy::too_many_arguments)]
    pub fn put_stand_in(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        scope: &AssetScope,
        entity: EntityId,
        chunk: &TerrainChunk,
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: TerrainSplat<'_>,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        scene_dir: &Path,
    ) {
        self.queue = Some(queue.clone());
        let (Some(tp), Some(layout)) = (&self.pipeline, &self.transform_layout) else {
            return;
        };
        let tc = self
            .textures
            .get_or_insert_with(|| TextureCache::new(device, queue));
        if let Some(at) = self.stand_ins.iter().position(|t| t.entity == Some(entity)) {
            let old = self.stand_ins.remove(at);
            for name in old.names.all() {
                tc.remove_texture(name);
            }
        }
        let mut terrain = TerrainRenderer {
            names: TextureNames::of(self.named),
            entity: Some(entity),
            stand_in: true,
            ..Default::default()
        };
        self.named += 1;
        terrain.load_material(
            device,
            queue,
            tp,
            tc,
            scope,
            texture_tile,
            metallic,
            roughness,
            splat,
            layer_paths,
            surfaces,
            scene_dir,
            Some(&mut self.kept),
            Take::Kept,
        );
        terrain.total_chunks = 1;
        terrain.upload_chunks(
            device,
            queue,
            layout,
            std::slice::from_ref(chunk),
            transform,
        );
        self.stand_ins.push(terrain);
    }

    /// The stand-ins put (#1893), drawn now or not.
    pub fn stand_in_count(&self) -> usize {
        self.stand_ins.len()
    }

    /// The stand-ins drawn now: those whose entity has no terrain in.
    pub fn stand_ins_drawn(&self) -> usize {
        self.stand_ins.iter().filter(|s| self.shows(s)).count()
    }

    /// Whether stand-in `s` draws: its tile isn't in.
    fn shows(&self, s: &TerrainRenderer) -> bool {
        !self.terrains.iter().any(|t| t.entity == s.entity)
    }

    /// Everything drawn, in item order: the terrains, then the stand-ins
    /// of the tiles that aren't in.
    fn drawn(&self) -> impl Iterator<Item = &TerrainRenderer> {
        self.terrains
            .iter()
            .chain(self.stand_ins.iter().filter(|s| self.shows(s)))
    }

    /// `terrain`'s own maps dropped from the cache.
    fn forget_maps(&mut self, terrain: &TerrainRenderer) {
        if let Some(tc) = &mut self.textures {
            for name in terrain.names.all() {
                tc.remove_texture(name);
            }
        }
    }

    /// Write `entity`'s staged splat map (`rgba`, the size it was staged
    /// at: [`TerrainSplat::Reserved`]) from row `from` on, until
    /// `budget_ms` has passed (`None`: all of it; a slice at least). The
    /// next row is returned: the map's height once it is all written.
    pub fn stage_splat(
        &mut self,
        queue: &wgpu::Queue,
        entity: EntityId,
        rgba: &[u8],
        from: u32,
        budget_ms: Option<f64>,
    ) -> u32 {
        const ROWS: u32 = 64;
        let (Some(tc), Some(terrain)) = (
            &self.textures,
            self.staging.iter().find(|t| t.entity == Some(entity)),
        ) else {
            return from;
        };
        let Some((_, height)) = tc.get_dimensions(&terrain.names.splat) else {
            return from;
        };
        let start = web_time::Instant::now();
        let mut next = from;
        while next < height {
            if let Err(e) = tc.write_rgba_rows(queue, &terrain.names.splat, next, ROWS, rgba) {
                tracing::warn!("terrain splat map: {e}");
                return height;
            }
            next = (next + ROWS).min(height);
            if budget_ms.is_some_and(|b| start.elapsed().as_secs_f64() * 1000.0 >= b) {
                break;
            }
        }
        next
    }

    /// The first terrain, made if there is none, the rest forgotten: what
    /// the terrain editor draws its one terrain into.
    fn only(&mut self) -> &mut TerrainRenderer {
        self.terrains.truncate(1);
        if self.terrains.is_empty() {
            self.terrains.push(TerrainRenderer::default());
            self.named = self.named.max(1);
        }
        &mut self.terrains[0]
    }

    /// Load chunks from raw data (heightmap-generated chunks and the splat
    /// map's RGBA, `splat_res` a side), the layers' paths from `spec_dir`:
    /// the terrain editor's full upload. The feature's one terrain then.
    #[allow(clippy::too_many_arguments)]
    pub fn load_from_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        chunks: &[TerrainChunk],
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat_data: &[u8],
        splat_res: u32,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        spec_dir: &Path,
    ) {
        self.queue = Some(queue.clone());
        if self.pipeline.is_none() || self.transform_layout.is_none() {
            return;
        }
        let lod_distance = self.lod_distance;
        self.only().lod_distance = lod_distance;
        let (Some(tp), Some(layout)) = (&self.pipeline, &self.transform_layout) else {
            return;
        };
        let tc = self
            .textures
            .get_or_insert_with(|| TextureCache::new(device, queue));
        self.terrains[0].load_terrain_from_data(
            device,
            queue,
            tp,
            tc,
            layout,
            chunks,
            transform,
            texture_tile,
            metallic,
            roughness,
            splat_data,
            splat_res,
            layer_paths,
            surfaces,
            spec_dir,
        );
    }

    /// Only the first terrain's material again (#1855): its layers'
    /// colours and normal maps read from `spec_dir`, its uniforms and bind
    /// group made anew, the splat map and the chunks kept. The terrain
    /// editor's edit of a layer's file; nothing before a load.
    #[allow(clippy::too_many_arguments)]
    pub fn reload_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        spec_dir: &Path,
    ) {
        let (Some(tp), Some(tc), Some(terrain)) = (
            &self.pipeline,
            self.textures.as_mut(),
            self.terrains.first_mut(),
        ) else {
            return;
        };
        terrain.reload_material_from_data(
            device,
            queue,
            tp,
            tc,
            [texture_tile, metallic, roughness],
            layer_paths,
            surfaces,
            spec_dir,
        );
    }

    /// The first terrain's `texture_tile`, `metallic`, `roughness` and
    /// layer surfaces written into its material in place (#1855): two
    /// buffer writes, no texture read, no new buffer or bind group, so the
    /// terrain editor's sliders show at once. A layer's normal map draws
    /// if it was loaded; a changed path is [`Self::reload_material`]'s.
    pub fn set_surfaces(
        &mut self,
        queue: &wgpu::Queue,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        surfaces: &[LayerSurface; 4],
    ) {
        if let (Some(tc), Some(terrain)) = (&self.textures, self.terrains.first_mut()) {
            terrain.write_surfaces(queue, tc, [texture_tile, metallic, roughness], surfaces);
        }
    }

    /// Only the first terrain's geometry again, the material kept: a brush
    /// stroke.
    pub fn reload_geometry(
        &mut self,
        device: &wgpu::Device,
        chunks: &[TerrainChunk],
        transform: &Transform,
    ) {
        if let (Some(layout), Some(queue), Some(terrain)) = (
            &self.transform_layout,
            &self.queue,
            self.terrains.first_mut(),
        ) {
            terrain.reload_terrain_geometry(device, queue, layout, chunks, transform);
        }
    }

    /// Write the first terrain's splat map's texels in place (the terrain
    /// editor's paint): `rgba` the size the map was loaded at.
    pub fn update_splat(&self, queue: &wgpu::Queue, rgba: &[u8]) -> Result<(), String> {
        match (&self.textures, self.terrains.first()) {
            (Some(tc), Some(terrain)) => tc.update_rgba(queue, &terrain.names.splat, rgba),
            _ => Err("no terrain is loaded".into()),
        }
    }

    /// Name the entity the first terrain belongs to (#310): a `style_mask`
    /// (or a style's own component) on it, or on an ancestor, then masks the
    /// chunks like any styled mesh. `None` leaves the terrain unmasked.
    /// [`put`](Self::put) names each terrain's itself.
    pub fn set_entity(&mut self, entity: Option<EntityId>) {
        if let Some(terrain) = self.terrains.first_mut() {
            terrain.entity = entity;
        }
    }

    /// Change `entity`'s terrain's material at run time (#1698): its
    /// `texture_tile`, `metallic` and `roughness`, written into the uniform
    /// every chunk of it shares, so the next frame draws them. One 12-byte
    /// write, no new buffer or bind group (and, for a layered terrain, its
    /// layers' roughness again, the ones that take the terrain's); nothing
    /// when no terrain of `entity` is loaded. Its stand-in (#1893), if it
    /// has one, takes the same.
    pub fn set_material(
        &mut self,
        queue: &wgpu::Queue,
        entity: EntityId,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
    ) {
        for terrain in self.of_entity(entity) {
            let Some(buf) = &terrain.material_buffer else {
                continue;
            };
            // texture_tile, metallic, roughness lead TerrainUniforms; the
            // per-frame flags at byte 12 are left as they are
            queue.write_buffer_counted(
                buf,
                0,
                bytemuck::cast_slice(&[texture_tile, metallic, roughness]),
            );
            if terrain.layered {
                queue.write_buffer_counted(
                    buf,
                    std::mem::offset_of!(TerrainUniforms, layers) as u64,
                    bytemuck::cast_slice(&terrain.layer_roughness(roughness)),
                );
            }
        }
    }

    /// Change `entity`'s terrain's layer surfaces at run time (#1856): a
    /// script's `layerN_roughness` or `layerN_triplanar`, with the material's
    /// three. Two writes into the uniform its chunks share (the three at 0,
    /// the 32-byte layer tail at 32), no new buffer or bind group. The
    /// surfaces decide which shader draws it from the next frame: the first
    /// that asks for something makes a plain terrain layered (the layered
    /// pipeline is built at that frame's prepare, as the first layered
    /// terrain's always is), and once all four are plain again it draws
    /// through `fs_main`. A layer's normal flag follows whether its map was
    /// loaded at the bind; a `normal` path that changed loads nothing. Its
    /// stand-in, if it has one, takes the same; nothing when no terrain of
    /// `entity` is loaded.
    pub fn set_layers(
        &mut self,
        queue: &wgpu::Queue,
        entity: EntityId,
        material: [f32; 3],
        surfaces: &[LayerSurface; 4],
    ) {
        let Some(tc) = &self.textures else {
            return;
        };
        for terrain in self
            .terrains
            .iter_mut()
            .chain(&mut self.stand_ins)
            .filter(|t| t.entity == Some(entity))
        {
            terrain.write_surfaces(queue, tc, material, surfaces);
        }
    }

    /// `entity`'s terrain and its stand-in, those loaded.
    fn of_entity(&self, entity: EntityId) -> impl Iterator<Item = &TerrainRenderer> {
        self.terrains
            .iter()
            .chain(&self.stand_ins)
            .filter(move |t| t.entity == Some(entity))
    }

    /// Distance LOD for the next load or put (#1822): a chunk draws whole
    /// within `metres` of the camera, every second vertex out to twice that
    /// and every fourth past it, each level hanging skirts so no seam opens
    /// between neighbours drawn at different levels. The core picks each
    /// camera's level before the shadow pass, so the shadows cast the level
    /// the camera sees, and the quality key `lod_scale` scales the
    /// switches. 0 (the default, and after `clear`) draws every chunk
    /// whole, as before.
    pub fn set_lod_distance(&mut self, metres: f32) {
        self.lod_distance = if metres.is_finite() {
            metres.max(0.0)
        } else {
            0.0
        };
    }

    /// Whether the next terrain put is a far ring (#1890): its layers'
    /// colours load with their mips, since it is seen from kilometres off,
    /// and it casts no shadow, since it lies past the last cascade. The put
    /// takes it and puts it back to false, so every other terrain draws as
    /// it did.
    pub fn set_far(&mut self, far: bool) {
        self.far = far;
    }

    /// Keep what the scene's far rings were built round (#1945): the whole
    /// range's box and border as the bind saw it, tiles in or not, which a
    /// ring rebuilt when its recipe is saved stands round again (the tiles
    /// in by then aren't the range). Kept until `clear`.
    pub fn keep_rim(&mut self, rim: Option<crate::far::Rim>) {
        self.rim = rim;
    }

    /// What [`keep_rim`](Self::keep_rim) kept.
    pub fn rim(&self) -> Option<&crate::far::Rim> {
        self.rim.as_ref()
    }

    /// Forget every loaded terrain and its maps (a scene's teardown, or the
    /// next bind).
    pub fn clear(&mut self) {
        if let Some(tc) = &mut self.textures {
            for terrain in self
                .terrains
                .iter()
                .chain(&self.staging)
                .chain(&self.stand_ins)
            {
                for name in terrain.names.all() {
                    tc.remove_texture(name);
                }
            }
            self.kept.forget(tc);
        }
        self.terrains.clear();
        self.staging.clear();
        self.stand_ins.clear();
        self.named = 0;
        self.lod_distance = 0.0;
        self.rim = None;
        if let Some(tracks) = &mut self.tracks {
            tracks.forget(&mut []);
        }
    }

    /// Hand the GPU the tracks `field` changed since the last call (#1987):
    /// the terrain package's subsystem calls it once a frame, at its sync,
    /// after every stamp of the frame. Pages over a drawn terrain go into
    /// the atlas (what changed of each, a rectangle a level), each terrain a
    /// page lies over gets its page table, and a page over no drawn terrain
    /// gives its slot back. The stand-ins drawn are drawn terrains (#2272):
    /// a tile streamed out leaves its tracks on its stand-in. One whose tile
    /// is in lets its table go, and takes the pages afresh when it shows
    /// again.
    pub fn sync_tracks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        field: &mut flint_geometry::tracks::TrackField,
    ) -> TrackSync {
        let tiles_in: Vec<_> = self.terrains.iter().map(|t| t.entity).collect();
        let mut drawn: Vec<&mut TerrainRenderer> = self.terrains.iter_mut().collect();
        for s in &mut self.stand_ins {
            if tiles_in.contains(&s.entity) {
                s.forget_tracks();
            } else {
                drawn.push(s);
            }
        }
        let gpu = self
            .tracks
            .get_or_insert_with(|| tracks::TrackGpu::new(device));
        let synced = gpu.sync(device, queue, &mut drawn, field);
        // Their pipelines now, not at the next prepare (#2288): the player
        // prepares its renderer before the stage that calls this, so the
        // first stamps would wait a frame to be drawn
        self.build_tracked(device);
        synced
    }

    /// The tracked lit pipelines (#1987), the first time a terrain has
    /// tracks over it: at the sync that put them there, or the prepare
    /// after the lit pipeline is built. Their debug views' twins (#2273)
    /// too, once a debug view has asked for the debug pipelines.
    fn build_tracked(&mut self, device: &wgpu::Device) {
        if self.tracked_count() == 0 {
            return;
        }
        let (Some(lit), Some(tracks)) = (&self.pipeline, &self.tracks) else {
            return;
        };
        if self.tracked.is_none() {
            self.tracked = Some(Arc::new(lit.tracked_pipelines(device, tracks.layout())));
        }
        if self.tracked_debug.is_none() && self.debug.is_some() {
            self.tracked_debug = Some(Arc::new(
                lit.tracked_debug_pipelines(device, tracks.layout()),
            ));
        }
    }

    /// How many drawn terrains have tracks over them (#1987), the stand-ins
    /// drawn among them (#2272).
    pub fn tracked_count(&self) -> usize {
        self.drawn().filter(|t| t.tracks.is_some()).count()
    }

    /// The track pages in the atlas and its bytes (#1987).
    pub fn track_pages(&self) -> (usize, u64) {
        self.tracks
            .as_ref()
            .map_or((0, 0), |t| (t.resident(), t.bytes()))
    }

    /// The chunks the last full loads made, every terrain's.
    pub fn total_chunks(&self) -> u32 {
        self.terrains.iter().map(|t| t.total_chunks).sum()
    }

    /// The chunks loaded now, which each frame draws as its items.
    pub fn chunk_count(&self) -> usize {
        self.terrains.iter().map(|t| t.draws.len()).sum()
    }

    /// The terrains loaded now.
    pub fn terrain_count(&self) -> usize {
        self.terrains.len()
    }

    /// The entity the first loaded terrain belongs to.
    pub fn entity(&self) -> Option<EntityId> {
        self.terrains.first().and_then(|t| t.entity)
    }

    /// Whether a loaded terrain draws through the layered stages (#1823):
    /// a layer of it has a normal map, its own roughness or triplanar on.
    pub fn layered(&self) -> bool {
        self.drawn().any(|t| t.layered)
    }

    /// The levels a chunk of any terrain has at most: an item's number
    /// counts by it (chunk `n` of every terrain's, in order, level `l` is
    /// item `n * stride + l`).
    fn stride(&self) -> u32 {
        self.drawn().map(|t| t.stride).max().unwrap_or(1).max(1)
    }

    /// The terrain and its chunk an item's chunk number `n` is.
    fn locate(&self, mut n: usize) -> Option<(&TerrainRenderer, usize)> {
        for terrain in self.drawn() {
            if n < terrain.draws.len() {
                return Some((terrain, n));
            }
            n -= terrain.draws.len();
        }
        None
    }

    /// The name of the pipeline `draw_items` binds for a chunk in the
    /// scene pass under `view` (#1817), the choice it makes: a debug view's
    /// `fs_debug`, the overlay's lit under its lines, else lit, each plain
    /// or layered (#1823), each with its tracked twin (#1987, #2273).
    fn pipeline_name(&self, layered: bool, tracked: bool, view: DebugMode) -> &'static str {
        let lit =
            !(self.debug.is_some() && (view.as_u32() != 0 || view == DebugMode::WireframeOverlay));
        if tracked && lit && self.tracked.is_some() {
            return match layered {
                true => "terrain layered tracked",
                false => "terrain tracked",
            };
        }
        if tracked && !lit && self.tracked_debug.is_some() {
            return match (view.as_u32() != 0, layered) {
                (true, false) => "terrain debug tracked",
                (true, true) => "terrain debug layered tracked",
                (false, false) => "terrain under lines tracked",
                (false, true) => "terrain layered under lines tracked",
            };
        }
        match (self.debug.is_some(), layered) {
            (true, false) if view.as_u32() != 0 => "terrain debug",
            (true, true) if view.as_u32() != 0 => "terrain debug layered",
            (true, false) if view == DebugMode::WireframeOverlay => "terrain under lines",
            (true, true) if view == DebugMode::WireframeOverlay => "terrain layered under lines",
            (_, true) if self.layered.is_some() => "terrain layered",
            _ => "terrain",
        }
    }

    /// The pipeline a terrain's chunks draw through in the scene pass, and
    /// its tracks' group 3 when it draws through a tracked twin (#1987): a
    /// debug view draws through `fs_debug` and the wireframe overlay lit
    /// under its lines (#1692), once their pipelines are made; a layered
    /// terrain (#1823) through each one's layered twin; a chunk with tracks
    /// near it (`tracked`, [`TerrainRenderer::tracked`], #2274) through the
    /// tracked twins, the debug views' too (#2273), once they are made.
    fn scene_pipeline<'a>(
        &'a self,
        lit: &'a TerrainPipeline,
        terrain: &'a TerrainRenderer,
        tracked: bool,
    ) -> (&'a wgpu::RenderPipeline, Option<&'a wgpu::BindGroup>) {
        let layered = terrain.layered;
        let debug_view = self.debug.is_some()
            && (self.view.as_u32() != 0 || self.view == DebugMode::WireframeOverlay);
        if let (true, true, Some(t), Some(d)) =
            (debug_view, tracked, &terrain.tracks, &self.tracked_debug)
        {
            let p = match (self.view.as_u32() != 0, layered) {
                (true, false) => &d.shaded,
                (true, true) => &d.shaded_layered,
                (false, false) => &d.lit_under_lines,
                (false, true) => &d.layered_under_lines,
            };
            return (p, Some(&t.bind_group));
        }
        let pipeline = match (&self.debug, &self.layered) {
            (Some(d), _) if self.view.as_u32() != 0 => match layered {
                true => &d.shaded_layered,
                false => &d.shaded,
            },
            (Some(d), _) if self.view == DebugMode::WireframeOverlay => match layered {
                true => &d.layered_under_lines,
                false => &d.lit_under_lines,
            },
            _ => match (&terrain.tracks, &self.tracked) {
                (Some(t), Some(p)) if tracked => {
                    let p = match layered {
                        true => &p.layered,
                        false => &p.plain,
                    };
                    return (p, Some(&t.bind_group));
                }
                _ => match &self.layered {
                    Some(l) if layered => &**l,
                    _ => &lit.pipeline,
                },
            },
        };
        (pipeline, None)
    }

    /// The layered lit pipeline over the lit one, keyed as it is.
    fn layered_pipeline(
        device: &wgpu::Device,
        lit: &TerrainPipeline,
        key: (wgpu::TextureFormat, u32),
    ) -> Arc<wgpu::RenderPipeline> {
        flint_render::pipeline_cache::shared(device, "scene: terrain layered", key, || {
            lit.layered_pipeline(device)
        })
    }

    /// The debug views' pipelines over the lit one, keyed as it is.
    fn debug_pipelines(
        device: &wgpu::Device,
        lit: &TerrainPipeline,
        key: (wgpu::TextureFormat, u32),
    ) -> Arc<TerrainDebugPipelines> {
        flint_render::pipeline_cache::shared(device, "scene: terrain debug", key, || {
            lit.debug_pipelines(device)
        })
    }
}

/// How far past a switch distance, as a share of `lod_distance`, a chunk
/// keeps the level it was drawn at (#1861): 10 m at the usual 160. The
/// pick keeps no memory, so without it a camera sitting on a switch could
/// flip a chunk between two levels frame to frame.
pub const SWITCH_MARGIN: f32 = 1.0 / 16.0;

/// The camera distances level `level` of `levels` draws at, for a terrain
/// whose full level reaches `lod_distance` (#1822): the full level within
/// it, each next one out to twice the last one's reach, the coarsest to any
/// distance. Each switch moves by [`SWITCH_MARGIN`] in the favour of the
/// level the chunk was `held` at last frame: out while it was this side's
/// finer level or finer still, in while it was coarser, where it stays
/// with no level held. The two bands of a switch read the same distance,
/// so exactly one level draws from anywhere.
pub fn band(lod_distance: f32, level: usize, levels: usize, held: Option<u8>) -> (f32, f32) {
    let margin = lod_distance * SWITCH_MARGIN;
    // The switch from level `b` to `b + 1`
    let switch = |b: usize| {
        let at = lod_distance * (1u32 << b) as f32;
        match held {
            None => at,
            Some(h) if (h as usize) <= b => at + margin,
            Some(_) => at - margin,
        }
    };
    let near = if level == 0 { 0.0 } else { switch(level - 1) };
    let far = if level + 1 == levels {
        f32::INFINITY
    } else {
        switch(level)
    };
    (near, far)
}

/// A chunk's level `l` of `levels` as the core culls it: its [`band`],
/// held by the level the chunk drew at, over the chunk's world box.
/// `prepare` pushes it and `camera` asks it again with the same `held`, so
/// both read the same switch.
fn lod_of(
    lod_distance: f32,
    held: Option<u8>,
    draw: &TerrainDrawCall,
    l: usize,
    levels: usize,
) -> FeatureLod {
    let (near, far) = band(lod_distance, l, levels, held);
    FeatureLod {
        near,
        far,
        ref_min: draw.aabb_min,
        ref_max: draw.aabb_max,
    }
}

impl TerrainRenderer {
    /// What a camera writes for this terrain: each chunk's transform, and
    /// the material's frame flags (tonemapping, the debug view and the
    /// chunk grid, #1692, after texture_tile, metallic, roughness).
    fn write_camera(&self, cx: &CameraCx<'_>) {
        if let Some(buffers) = &self.buffers {
            // Every chunk's in one write, each into its slot (#1948)
            buffers.write_transforms(
                cx.queue,
                self.draws.len(),
                self.draws.iter().map(|chunk| TransformUniforms {
                    view_proj: cx.view_proj,
                    model: chunk.model,
                    model_inv_transpose: chunk.model_inv_transpose,
                    camera_pos: cx.camera_pos,
                    _pad: 0.0,
                }),
            );
        }
        if let Some(buf) = &self.material_buffer {
            let flags = TerrainFrameFlags {
                enable_tonemapping: cx.tonemapping,
                debug_mode: cx.debug_mode,
                _pad: 0,
                chunks: self.grid,
            };
            cx.queue.write_buffer_counted(
                buf,
                TerrainUniforms::FRAME_OFFSET,
                bytemuck::bytes_of(&flags),
            );
        }
    }
}

/// Whether `mode` is one of the wireframe views, which draw the chunks'
/// edges.
fn wireframe(mode: DebugMode) -> bool {
    mode == DebugMode::WireframeOverlay || mode == DebugMode::WireframeOnly
}

impl RenderFeature for TerrainFeature {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn kinds(&self) -> &'static [KindAnswers] {
        &KINDS
    }

    fn places(&self) -> &'static [PlaceAt] {
        &[]
    }

    fn build_pipelines(&mut self, cx: &PipelineCx<'_>) {
        let (device, format, samples) = (cx.device, cx.format, cx.samples);
        let layouts = cx.layouts;
        // Kept across renderers on the device by the set's key (#911)
        let lit =
            flint_render::pipeline_cache::shared(device, "scene: terrain", cx.cache_key(), || {
                TerrainPipeline::new(device, format, layouts.transform, layouts.lights, samples)
            });
        // The debug views, made again at the new sample count once a view
        // has asked for them (as `Present` made them)
        if self.debug.is_some() {
            self.debug = Some(Self::debug_pipelines(device, &lit, cx.cache_key()));
        }
        if self.layered.is_some() {
            self.layered = Some(Self::layered_pipeline(device, &lit, cx.cache_key()));
        }
        if self.tracked.is_some() {
            self.tracked = self
                .tracks
                .as_ref()
                .map(|t| Arc::new(lit.tracked_pipelines(device, t.layout())));
        }
        if self.tracked_debug.is_some() {
            self.tracked_debug = self
                .tracks
                .as_ref()
                .map(|t| Arc::new(lit.tracked_debug_pipelines(device, t.layout())));
        }
        self.pipeline = Some(lit);
        self.transform_layout = Some(layouts.transform.clone());
    }

    fn new_view(&self) -> Option<Box<dyn std::any::Any + Send>> {
        None
    }

    fn swap_view(&mut self, _: &mut Box<dyn std::any::Any + Send>) {}

    fn bind_scene(&mut self, _: &mut BindCx<'_>, _: &FlintWorld) {
        // The last scene's terrain goes; the package's scene binder builds
        // this one's after (`scene::bind_terrain`)
        self.clear();
    }

    fn prepare(&mut self, cx: &mut PrepareCx<'_>, _: &FlintWorld, _: &FeatureInputs<'_>) {
        if self.drawn().all(|t| t.draws.is_empty()) {
            return;
        }
        // A layered terrain (#1823): its pipeline, the first frame one draws
        if self.layered() && self.layered.is_none() {
            if let Some(lit) = &self.pipeline {
                let key = (lit.format(), lit.sample_count());
                self.layered = Some(Self::layered_pipeline(cx.device, lit, key));
            }
        }
        // A debug view of a terrain (#1692): its pipelines and, for the two
        // wireframes, each chunk shape's edges, made the first frame one draws
        let lines = wireframe(cx.debug);
        if lines || cx.debug.as_u32() != 0 {
            if self.debug.is_none() {
                if let Some(lit) = &self.pipeline {
                    let key = (lit.format(), lit.sample_count());
                    self.debug = Some(Self::debug_pipelines(cx.device, lit, key));
                }
            }
            if lines {
                for terrain in self.terrains.iter_mut().chain(&mut self.stand_ins) {
                    terrain.ensure_wires(cx.device);
                }
            }
        }
        // Tracks over a terrain (#1987): their pipelines, if no sync built
        // them, and their debug views' (#2273) now the debug ones are made
        self.build_tracked(cx.device);
        let stride = self.stride();
        // The pipeline `draw_items` binds, by name, for the description
        // (#1817): plain and layered
        let names = [false, true].map(|layered| {
            [false, true].map(|tracked| self.pipeline_name(layered, tracked, cx.debug))
        });
        // An item a chunk level (#1822): with one level, a chunk's item at
        // every distance, as before; with more, each level's band, of which
        // the core keeps the one each camera's distance picks, its switches
        // held toward the level the chunk drew at last (#1861). Chunks are
        // numbered on through every terrain (#1888)
        let mut base = 0u32;
        for chunks in &mut self.terrains {
            let entity = chunks.entity;
            chunks.held.clone_from(&chunks.drawn);
            if let Some(tracks) = &mut chunks.tracks {
                tracks.refit(&chunks.draws);
            }
            for (n, d) in chunks.draws.iter().enumerate() {
                let levels = d.levels.len();
                let held = chunks.held.get(n).copied().flatten();
                for (l, level) in d.levels.iter().enumerate() {
                    let lod = (levels > 1).then(|| lod_of(chunks.lod_distance, held, d, l, levels));
                    cx.push(
                        CHUNK,
                        FeatureItem {
                            entity,
                            blend: Blend::Opaque,
                            casts_shadow: !chunks.far,
                            index: (base + n as u32) * stride + l as u32,
                            mesh: Some(MeshRef {
                                vertex: d.vertex_buffer.clone(),
                                vertex_offset: d.vertex_offset,
                                index: level.index_buffer.clone(),
                                index_count: level.index_count,
                                model: d.model,
                                transform: d.transform_bind_group.clone(),
                                material: None,
                                double_sided: false,
                                bones: None,
                                shadow_bones: None,
                                kept: None,
                            }),
                            bounds: Some((d.aabb_min, d.aabb_max)),
                            triangles: 0,
                            pipeline: names[usize::from(chunks.layered)]
                                [usize::from(chunks.tracked(n))],
                            instances: 1,
                            soft_edge: false,
                            lod,
                        },
                    );
                }
            }
            base += chunks.draws.len() as u32;
        }
        // The stand-ins of the tiles not in (#1893): one item each, at every
        // distance, after every terrain's, cast as their tiles would be
        for s in self.stand_ins.iter().filter(|s| self.shows(s)) {
            for (n, d) in s.draws.iter().enumerate() {
                let Some(level) = d.levels.first() else {
                    continue;
                };
                cx.push(
                    CHUNK,
                    FeatureItem {
                        entity: s.entity,
                        blend: Blend::Opaque,
                        casts_shadow: true,
                        index: (base + n as u32) * stride,
                        mesh: Some(MeshRef {
                            vertex: d.vertex_buffer.clone(),
                            vertex_offset: d.vertex_offset,
                            index: level.index_buffer.clone(),
                            index_count: level.index_count,
                            model: d.model,
                            transform: d.transform_bind_group.clone(),
                            material: None,
                            double_sided: false,
                            bones: None,
                            shadow_bones: None,
                            kept: None,
                        }),
                        bounds: Some((d.aabb_min, d.aabb_max)),
                        triangles: 0,
                        pipeline: names[usize::from(s.layered)][usize::from(s.tracks.is_some())],
                        instances: 1,
                        soft_edge: false,
                        lod: None,
                    },
                );
            }
            base += s.draws.len() as u32;
        }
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

    fn camera(&mut self, cx: &CameraCx<'_>) {
        self.view = cx.debug;
        // The stand-ins drawn (#1893): one level, so no level to keep
        for s in self.stand_ins.iter().filter(|s| self.shows(s)) {
            s.write_camera(cx);
        }
        for chunks in &mut self.terrains {
            // The level the core keeps of each chunk for this camera
            // (#1861): the band `prepare` pushed that `drawn_from` takes,
            // the core's own rule on the same numbers, kept for the next
            // frame's switch margin
            chunks.drawn.resize(chunks.draws.len(), None);
            for (n, d) in chunks.draws.iter().enumerate() {
                let levels = d.levels.len();
                let held = chunks.held.get(n).copied().flatten();
                chunks.drawn[n] = (levels > 1)
                    .then(|| {
                        (0..levels).find(|&l| {
                            lod_of(chunks.lod_distance, held, d, l, levels)
                                .drawn_from(cx.camera_pos, cx.lod_scale)
                        })
                    })
                    .flatten()
                    .map(|l| l as u8);
            }
            chunks.write_camera(cx);
        }
    }

    fn encode(&mut self, _: Place, _: &mut EncodeCx<'_>) {}

    fn draw(&self, _: Place, _: &mut PassCx<'_, '_>) {}

    fn records(&self, _: Place) -> Records {
        Records::Yes
    }

    fn casts_into(&self, _: usize, _: Option<f32>) -> bool {
        false
    }

    fn grab(&self, _: &mut EncodeCx<'_>) {}

    fn draws_at(&self, _: Place) -> bool {
        false
    }

    fn targets(&self) -> Vec<(&'static str, wgpu::Texture)> {
        Vec::new()
    }

    /// Its cache: every terrain's splat map, the layers and normal maps
    /// once a file (#1924), the stand-ins' and staged tiles' too.
    fn texture_bytes(&self) -> u64 {
        self.textures.as_ref().map_or(0, TextureCache::bytes) + self.track_pages().1
    }

    fn listed(&self, _: Place, _: &mut dyn FnMut(Listed)) -> bool {
        false
    }

    fn draw_items(&self, pass: PassKind, cx: &mut PassCx<'_, '_>, items: &[&FeatureDraw]) {
        let Some(lit) = &self.pipeline else {
            return;
        };
        // Each item's terrain, chunk and level (#1822: item `n * stride +
        // l`, chunks numbered on through every terrain, #1888)
        let stride = self.stride();
        let chunks = || {
            items.iter().filter_map(move |item| {
                let (terrain, n) = self.locate((item.index / stride) as usize)?;
                let draw = terrain.draws.get(n)?;
                Some((
                    terrain,
                    n,
                    draw,
                    draw.levels.get((item.index % stride) as usize)?,
                ))
            })
        };
        // A terrain's material, bound when the run moves to another
        // terrain (one bind for a scene of one, as before)
        let same = |a: Option<&TerrainRenderer>, b: &TerrainRenderer| {
            a.is_some_and(|a| std::ptr::eq(a, b))
        };
        match pass {
            PassKind::Scene => {
                // A debug view draws a chunk through `fs_debug`, and the
                // wireframe overlay lit under its lines (#1692), once their
                // pipelines are made; a layered terrain (#1823) through
                // each one's layered twin
                // A chunk with tracks near it through the tracked twin, the
                // rest of its terrain through the plain one (#2274): bound
                // again when the run moves from one to the other
                let mut bound: Option<&TerrainRenderer> = None;
                let mut bound_tracked = false;
                for (terrain, n, draw, level) in chunks() {
                    let tracked = terrain.tracked(n);
                    if !same(bound, terrain) || tracked != bound_tracked {
                        let Some(material) = &terrain.material_bind_group else {
                            continue;
                        };
                        // Its twin in a replay's overdraw view (#1817)
                        let (pipeline, tracks) = self.scene_pipeline(lit, terrain, tracked);
                        if !cx.set_pipeline(pipeline) {
                            continue;
                        }
                        cx.pass.set_bind_group(1, material, &[]);
                        cx.pass.set_bind_group(2, cx.lights, &[]);
                        if let Some(tracks) = tracks {
                            cx.pass.set_bind_group(3, tracks, &[]);
                        }
                        bound = Some(terrain);
                        bound_tracked = tracked;
                    }
                    cx.pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                    cx.pass
                        .set_vertex_buffer(0, draw.vertex_buffer.slice(draw.vertex_offset..));
                    cx.pass
                        .set_index_buffer(level.index_buffer.slice(..), wgpu::IndexFormat::Uint32);
                    cx.pass.draw_indexed(0..level.index_count, 0, 0..1);
                }
            }
            // The chunks' triangles as lines (#1692): each through `fs_wire`,
            // ink with its chunk's border in amber; for the wireframe view,
            // which has no lit terrain under them, every chunk's depth first
            PassKind::Wireframe { depth_first } => {
                let Some(debug) = &self.debug else {
                    return;
                };
                cx.pass.set_bind_group(2, cx.lights, &[]);
                if depth_first {
                    cx.pass.set_pipeline(&debug.depth);
                    let mut bound: Option<&TerrainRenderer> = None;
                    for (terrain, _, draw, level) in chunks() {
                        if !same(bound, terrain) {
                            let Some(material) = &terrain.material_bind_group else {
                                continue;
                            };
                            cx.pass.set_bind_group(1, material, &[]);
                            bound = Some(terrain);
                        }
                        cx.pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                        cx.pass
                            .set_vertex_buffer(0, draw.vertex_buffer.slice(draw.vertex_offset..));
                        cx.pass.set_index_buffer(
                            level.index_buffer.slice(..),
                            wgpu::IndexFormat::Uint32,
                        );
                        cx.pass.draw_indexed(0..level.index_count, 0, 0..1);
                    }
                }
                cx.pass.set_pipeline(&debug.wire);
                let mut bound: Option<&TerrainRenderer> = None;
                for (terrain, _, draw, level) in chunks() {
                    let Some((wire, count)) = terrain.wire_of(level) else {
                        continue;
                    };
                    if !same(bound, terrain) {
                        let Some(material) = &terrain.material_bind_group else {
                            continue;
                        };
                        cx.pass.set_bind_group(1, material, &[]);
                        bound = Some(terrain);
                    }
                    cx.pass.set_bind_group(0, &*draw.transform_bind_group, &[]);
                    cx.pass
                        .set_vertex_buffer(0, draw.vertex_buffer.slice(draw.vertex_offset..));
                    cx.pass
                        .set_index_buffer(wire.slice(..), wgpu::IndexFormat::Uint32);
                    cx.pass.draw_indexed(0..count, 0, 0..1);
                }
            }
            // Opaque: its veils are the core's depth, never its own
            PassKind::FogVeil | PassKind::StyleVeil => {}
        }
    }

    fn submitted(&mut self) {}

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

    /// A terrain edited at runtime is the scene's at load in a replay.
    fn fresh_only(&self, world: &FlintWorld) -> Vec<String> {
        if world.entities_with_component(comp::TERRAIN).is_empty() {
            return Vec::new();
        }
        vec!["terrain: runtime edits since load".into()]
    }

    fn capture_input(
        &self,
        _: &FeatureInputs<'_>,
        _: &FlintWorld,
        _: &mut InputFiles,
    ) -> Option<serde_json::Value> {
        // No input: a replay binds its scene, and the binder builds the terrain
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
        &[]
    }

    fn knob_mut(&mut self, _: &str) -> Option<KnobMut<'_>> {
        None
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

    /// The terrain's uniforms (#1692): the frame writes its flags at
    /// `TerrainUniforms::FRAME_OFFSET` as one struct, so the WGSL's members
    /// must sit where the Rust struct puts them, `chunks` (a `vec2`,
    /// aligned to 8) included.
    #[test]
    fn the_terrain_uniforms_are_laid_out_as_the_rust_struct() {
        let source = source();
        let module = naga::front::wgsl::parse_str(&source).expect("the terrain's WGSL parses");
        let (_, t) = module
            .types
            .iter()
            .find(|(_, t)| t.name.as_deref() == Some("TerrainUniforms"))
            .expect("TerrainUniforms");
        assert_eq!(
            t.inner.size(module.to_ctx()) as usize,
            std::mem::size_of::<TerrainUniforms>()
        );
        let naga::TypeInner::Struct { members, .. } = &t.inner else {
            panic!("TerrainUniforms is a struct");
        };
        let offset = |name: &str| {
            members
                .iter()
                .find(|m| m.name.as_deref() == Some(name))
                .unwrap_or_else(|| panic!("no member {name}"))
                .offset as usize
        };
        let frame = TerrainUniforms::FRAME_OFFSET as usize;
        assert_eq!(std::mem::offset_of!(TerrainUniforms, frame), frame);
        assert_eq!(offset("enable_tonemapping"), frame);
        assert_eq!(
            offset("debug_mode"),
            frame + std::mem::offset_of!(TerrainFrameFlags, debug_mode)
        );
        assert_eq!(
            offset("chunks"),
            frame + std::mem::offset_of!(TerrainFrameFlags, chunks)
        );
        // The layers' tail (#1823), which `set_material` rewrites by offset
        let layers = std::mem::offset_of!(TerrainUniforms, layers);
        assert_eq!(offset("layer_roughness"), layers);
        assert_eq!(
            offset("layer_flags"),
            layers + std::mem::offset_of!(TerrainLayerUniforms, flags)
        );
        assert_eq!(
            offset("layer_sparkle"),
            layers + std::mem::offset_of!(TerrainLayerUniforms, sparkle)
        );
    }

    /// A terrain with no layer asking for more than its colour draws
    /// through `fs_main`, as before #1823: only a surface that says
    /// something makes it layered.
    #[test]
    fn only_a_layer_that_asks_makes_the_terrain_layered() {
        assert!(LayerSurface::default().is_plain());
        let asks = [
            LayerSurface {
                normal: "ripples_normal.png".into(),
                ..Default::default()
            },
            LayerSurface {
                roughness: Some(0.1),
                ..Default::default()
            },
            LayerSurface {
                triplanar: true,
                ..Default::default()
            },
            LayerSurface {
                sparkle: 1.0,
                ..Default::default()
            },
        ];
        assert!(asks.iter().all(|s| !s.is_plain()));
    }

    /// The level a chunk at `distance` draws, its bands held by `held`:
    /// the core's own pick (`FeatureLod::drawn_from` over a point box).
    fn pick(distance: f32, held: Option<u8>) -> Vec<u8> {
        (0..3)
            .filter(|&l| {
                let (near, far) = band(160.0, l, 3, held);
                FeatureLod {
                    near,
                    far,
                    ref_min: [distance, 0.0, 0.0],
                    ref_max: [distance, 0.0, 0.0],
                }
                .drawn_from([0.0; 3], 1.0)
            })
            .map(|l| l as u8)
            .collect()
    }

    /// Exactly one level draws from any distance whatever level is held,
    /// and with none held the switches are #1822's: 160 and 320 m.
    #[test]
    fn one_level_draws_from_anywhere_whatever_is_held() {
        for held in [None, Some(0), Some(1), Some(2)] {
            for step in 0..2000 {
                let d = step as f32 * 0.25;
                assert_eq!(pick(d, held).len(), 1, "{d} m, held {held:?}");
            }
        }
        assert_eq!(pick(159.9, None), [0]);
        assert_eq!(pick(160.0, None), [1]);
        assert_eq!(pick(319.9, None), [1]);
        assert_eq!(pick(320.0, None), [2]);
    }

    /// The switch margin (#1861): a chunk keeps its level until the camera
    /// is `SWITCH_MARGIN` of `lod_distance` (10 m at 160) past the switch,
    /// either way, so a camera walked out and back switches at 170 m going
    /// and 150 m coming, and one rocking on 160 m never switches.
    #[test]
    fn a_chunk_keeps_its_level_until_the_camera_is_clear_of_the_switch() {
        let margin = 160.0 * SWITCH_MARGIN;
        assert_eq!(margin, 10.0);
        // Walk out from 100 m to 400 m and back, a frame a quarter metre,
        // each frame held by the last one's level, and note where it switched
        let mut held = None;
        let mut switches = Vec::new();
        let walk = (400..1600)
            .chain((400..1600).rev())
            .map(|q| q as f32 * 0.25);
        for d in walk {
            let level = pick(d, held)[0];
            if held.is_some_and(|h| h != level) {
                switches.push((d, held.unwrap(), level));
            }
            held = Some(level);
        }
        assert_eq!(
            switches,
            [(170.0, 0, 1), (330.0, 1, 2), (309.75, 2, 1), (149.75, 1, 0)]
        );
        // A camera rocking 5 m either side of the switch keeps what it had
        for first in [155.0, 165.0] {
            let mut held = Some(pick(first, None)[0]);
            let kept = held;
            for frame in 0..200 {
                let d = 160.0 + 5.0 * (frame as f32 * 0.7).sin();
                held = Some(pick(d, held)[0]);
                assert_eq!(held, kept, "frame {frame} at {d} m");
            }
        }
    }

    /// The module validates whole: the core's prelude and the terrain's own
    /// stages, as a driver is handed it.
    #[test]
    fn the_terrains_module_validates() {
        let source = source();
        let module = naga::front::wgsl::parse_str(&source).expect("the terrain's WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the terrain's module validates");
    }

    /// The tracked module (#1987) parses and validates, and the plain one
    /// is its first part to the byte: no frame without a track compiles
    /// anything new.
    #[test]
    fn the_tracked_module_validates_and_leaves_the_plain_one_as_it_was() {
        let source = tracked_source();
        assert!(source.starts_with(&self::source()));
        let module = naga::front::wgsl::parse_str(&source).expect("the tracked WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the tracked module validates");
        for entry in ["fs_tracked", "fs_layered_tracked"] {
            assert!(
                module.entry_points.iter().any(|e| e.name == entry),
                "{entry}"
            );
        }
        assert!(
            !self::source().contains("track"),
            "the plain module names no track"
        );
    }

    /// The tracked debug views' module (#2273) parses and validates with
    /// both debug stages and the lit twins the wireframe overlay draws, and
    /// the tracked lit module is its first part to the byte: a frame with
    /// tracks and no debug view compiles what it did.
    #[test]
    fn the_tracked_debug_module_validates_and_leaves_the_tracked_one_as_it_was() {
        let source = tracked_debug_source();
        assert!(source.starts_with(&tracked_source()));
        let module = naga::front::wgsl::parse_str(&source).expect("the tracked debug WGSL parses");
        naga::valid::Validator::new(
            naga::valid::ValidationFlags::all(),
            naga::valid::Capabilities::all(),
        )
        .validate(&module)
        .expect("the tracked debug module validates");
        for entry in [
            "fs_debug_tracked",
            "fs_debug_layered_tracked",
            "fs_tracked",
            "fs_layered_tracked",
        ] {
            assert!(
                module.entry_points.iter().any(|e| e.name == entry),
                "{entry}"
            );
        }
        assert!(
            !tracked_source().contains("fs_debug_tracked"),
            "the tracked lit module has no debug stage"
        );
    }

    /// The tracks' uniform is the WGSL's 48 bytes, its fields where the
    /// WGSL puts them, and the shader's page and cell shifts are the
    /// field's `PAGE` and `CELL` (#2274).
    #[test]
    fn the_track_uniforms_are_laid_out_as_the_wgsl() {
        use flint_geometry::tracks::{CELL, CELLS, PAGE};
        assert_eq!(std::mem::size_of::<TrackUniforms>(), 48);
        let u = TrackUniforms {
            first_page: [1, 2],
            page: 3,
            cols: 4,
            texel: 5.0,
            depth: 6.0,
            levels: 7,
            gradient_max: 8.0,
            table: [9, 10],
            reach: 11,
            pad: 12,
        };
        let words: &[u32] = bytemuck::cast_slice(bytemuck::bytes_of(&u));
        assert_eq!(&words[..4], &[1, 2, 3, 4]);
        assert_eq!(f32::from_bits(words[4]), 5.0);
        assert_eq!(words[6], 7);
        assert_eq!(&words[8..], &[9, 10, 11, 12]);
        let module = naga::front::wgsl::parse_str(&tracked_source()).expect("parses");
        let (_, ty) = module
            .types
            .iter()
            .find(|(_, t)| t.name.as_deref() == Some("TrackUniforms"))
            .expect("the WGSL's TrackUniforms");
        let naga::TypeInner::Struct { members, span } = &ty.inner else {
            panic!("a struct");
        };
        assert_eq!(*span as usize, std::mem::size_of::<TrackUniforms>());
        let offset = |name: &str| {
            members
                .iter()
                .find(|m| m.name.as_deref() == Some(name))
                .map(|m| m.offset)
        };
        assert_eq!(offset("table"), Some(32));
        assert_eq!(offset("reach"), Some(40));
        let wgsl = include_str!("tracks.wgsl");
        assert!(wgsl.contains(&format!(
            "TRACK_PAGE_SHIFT: u32 = {}u;",
            PAGE.trailing_zeros()
        )));
        assert!(wgsl.contains(&format!(
            "TRACK_CELL_SHIFT: u32 = {}u;",
            CELL.trailing_zeros()
        )));
        assert!(wgsl.contains(&format!("TRACK_CELLS: u32 = {CELLS}u;")));
        assert!(wgsl.contains(&format!("TRACK_FAST: f32 = {:.1};", tracks::FAST)));
    }

    /// Its one kind takes the core's old terrain rank, and the core keeps
    /// it no more (#1740).
    #[test]
    fn its_kind_takes_the_cores_old_rank() {
        assert_eq!(KINDS[0].band, Band::Ground(10));
        assert!(RESERVED_RANKS.iter().all(|(b, _)| *b != Band::Ground(10)));
    }

    /// A renderer with the terrain feature on a headless device, and the
    /// device; `None` without a GPU.
    fn renderer() -> Option<(flint_render::HeadlessContext, flint_render::SceneRenderer)> {
        let Ok(ctx) = pollster::block_on(flint_render::HeadlessContext::new(64, 64)) else {
            flint_render::gpu_select::skip_without_gpu("no GPU adapter");
            return None;
        };
        let renderer = flint_render::SceneRenderer::new_headless(
            &ctx.device,
            &ctx.queue,
            ctx.format,
            64,
            64,
            flint_render::RendererConfig {
                features: vec![Box::new(TerrainFeature::new())],
                ..Default::default()
            },
        );
        Some((ctx, renderer))
    }

    /// A tile of a range put as the bind puts it: no chunks (its maps are
    /// what this asks about), a 16 x 16 splat of its own, the four layers
    /// from `dir` (layer 0 with a normal map too).
    fn put_tile(
        ctx: &flint_render::HeadlessContext,
        renderer: &mut flint_render::SceneRenderer,
        dir: &Path,
        entity: u64,
        layers: &[String; 4],
    ) {
        let scope = AssetScope::for_scene(&dir.join("range.scene.toml"));
        let splat = vec![255u8; 16 * 16 * 4];
        let mut surfaces: [LayerSurface; 4] = Default::default();
        surfaces[0].normal = layers[1].clone();
        renderer
            .feature_mut::<TerrainFeature>()
            .expect("the terrain feature")
            .put(
                &ctx.device,
                &ctx.queue,
                &scope,
                EntityId(entity),
                &[],
                0,
                &Transform::default(),
                1.0,
                0.0,
                0.8,
                chunks::TerrainSplat::Pixels {
                    rgba: &splat,
                    width: 16,
                    height: 16,
                },
                layers,
                &surfaces,
                dir,
            );
    }

    fn textures(renderer: &flint_render::SceneRenderer) -> u64 {
        renderer.gpu_memory().model_textures
    }

    /// #1924's done-when: a 2 x 2 range's tiles name the same four layer
    /// files and hold one texture a file, their splat maps their own, and
    /// the renderer's GPU memory says so (the feature's cache is in its
    /// model textures). A tile put again, as a rebake puts it, reads no
    /// file and holds nothing more.
    #[test]
    fn a_ranges_tiles_upload_each_layer_once() {
        let Some((ctx, mut renderer)) = renderer() else {
            return;
        };
        let dir = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../../../tests/fixtures/scenes/terrain")
            .canonicalize()
            .expect("the terrain fixtures");
        let layers = ["grass.png", "dirt.png", "rock.png", "sand.png"].map(String::from);
        // One 16 x 16 RGBA8 splat map, one level
        let splat = 16 * 16 * 4;
        // Four 256 x 256 colours of one level, and a mipmapped normal map
        let layer = 256 * 256 * 4;
        let normal: u64 = (0..=8).map(|l| (256u64 >> l).pow(2) * 4).sum();

        let empty = textures(&renderer);
        put_tile(&ctx, &mut renderer, &dir, 1, &layers);
        let one = textures(&renderer);
        // The cache's three 1 x 1 defaults came with the first terrain
        assert_eq!(one - empty, splat + 4 * layer + normal + 3 * 4);

        for entity in 2..=4 {
            put_tile(&ctx, &mut renderer, &dir, entity, &layers);
        }
        let four = textures(&renderer);
        assert_eq!(four - one, 3 * splat, "each tile adds its splat map alone");

        put_tile(&ctx, &mut renderer, &dir, 1, &layers);
        assert_eq!(textures(&renderer), four, "a tile put again holds no more");

        let feature = renderer.feature::<TerrainFeature>().unwrap();
        assert_eq!(feature.terrain_count(), 4);
        let tc = feature.textures.as_ref().unwrap();
        for name in [
            "terrain_layer3",
            "terrain_layer3#3",
            "terrain_layer0_normal#2",
        ] {
            assert_eq!(tc.get_dimensions(name), Some((256, 256)), "{name}");
        }
    }

    /// A layer saved since the tiles were put is read again by the first
    /// tile put after (a rebake), and the others put after it take that:
    /// the old texture goes once no tile holds it.
    #[test]
    #[allow(clippy::disallowed_methods)] // a test writes its own files (#97)
    fn a_layer_file_changed_since_is_read_again_once_for_the_range() {
        let Some((ctx, mut renderer)) = renderer() else {
            return;
        };
        let fixtures =
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../../tests/fixtures/scenes/terrain");
        let dir = std::env::temp_dir().join(format!("flint-1924-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for name in ["grass.png", "dirt.png", "rock.png", "sand.png"] {
            std::fs::copy(fixtures.join(name), dir.join(name)).unwrap();
        }
        let layers = ["grass.png", "dirt.png", "rock.png", "sand.png"].map(String::from);
        put_tile(&ctx, &mut renderer, &dir, 1, &layers);
        put_tile(&ctx, &mut renderer, &dir, 2, &layers);
        let before = textures(&renderer);

        // Grass saved as a 257 x 257 image: another size, so another stamp
        std::fs::copy(fixtures.join("splatmap.png"), dir.join("grass.png")).unwrap();
        let size = |r: &flint_render::SceneRenderer, name: &str| {
            let f = r.feature::<TerrainFeature>().unwrap();
            f.textures.as_ref().unwrap().get_dimensions(name)
        };
        // A tile put again keeps its names: the first's have no `#n`
        put_tile(&ctx, &mut renderer, &dir, 1, &layers);
        assert_eq!(size(&renderer, "terrain_layer0"), Some((257, 257)));
        // The second tile holds the old one until it is put again
        assert_eq!(size(&renderer, "terrain_layer0#1"), Some((256, 256)));
        put_tile(&ctx, &mut renderer, &dir, 2, &layers);
        assert_eq!(size(&renderer, "terrain_layer0#1"), Some((257, 257)));
        let grown = (257 * 257 - 256 * 256) * 4;
        assert_eq!(textures(&renderer), before + grown, "one grass texture");

        let _ = std::fs::remove_dir_all(&dir);
    }
}
