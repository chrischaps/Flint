//! The loaded terrain, owned by [`TerrainRenderer`] (ADR 0118, #736): its
//! per-chunk draws and the one material bind group they share. The terrain
//! feature's state since #1740 (flint-render's `scene_renderer/terrain.rs`
//! before), which pushes one item a chunk each frame.
//!
//! Three loaders write it. The two full ones (`load_terrain`, which finds
//! the splat map by asset search, and `load_terrain_from_data`, which takes
//! it as raw RGBA) differ only in how the textures reach the cache; both
//! then build the material in [`TerrainRenderer::upload_material`]. All
//! three, the brush-sculpt `reload_terrain_geometry` too, make the chunk
//! draws in [`TerrainRenderer::upload_chunks`] (#918).

use super::chunk_buffers::{room_for, ChunkBuffers};
use super::pipeline::{
    normal_binding, ChunkLevel, TerrainDrawCall, TerrainFrameFlags, TerrainLayerUniforms,
    TerrainPipeline, TerrainUniforms, LAYER_NORMAL, LAYER_TRIPLANAR, NORMAL_SAMPLER,
};
use crate::terrain::LayerSurface;
use flint_core::file_watch::{self, Stamp};
use flint_core::project::AssetScope;
use flint_core::vfs;
use flint_core::Transform;
use flint_render::feature::{inverse_transpose, TransformUniforms};
use flint_render::gpu_counts::{CountedBuffer, CountedDevice, CountedQueue};
use flint_render::{MapKind, TextureCache};
use std::path::Path;
use std::sync::Arc;

/// A skirt vertex's alpha (#1922): `terrain_shader.wgsl`'s `vs_main` draws
/// a vertex whose alpha is under a half `SKIRT_DEPTH` deeper. The ground's
/// is 1, so its depth is the bytes it always was.
pub(crate) const SKIRT_ALPHA: f32 = 0.0;

/// Where a terrain's splat map comes from (#1697): a file the scene names,
/// found by the project's search, or the pixels a recipe's bake made.
/// Both reach the cache as the same texture (sRGB, one level), so a terrain
/// made from its recipe draws as one made from the PNG its bake wrote.
#[derive(Debug, Clone, Copy)]
pub enum TerrainSplat<'a> {
    /// No splat map: the material reads white.
    None,
    /// A name the project's search takes from the scene's folder.
    File(&'a str),
    /// RGBA8 weights, `width` by `height` texels (a tile's window of its
    /// range's map need not be square, #1888).
    Pixels {
        rgba: &'a [u8],
        width: u32,
        height: u32,
    },
    /// A texture of that size with nothing in it yet (#1889): a streamed
    /// tile's, whose pixels `TerrainFeature::stage_splat` writes a slice of
    /// rows a frame before it is drawn.
    Reserved { width: u32, height: u32 },
}

/// The texture cache's name for the terrain's splat map, loaded as
/// [`MapKind::Weights`] (#1835): read linear, held at its edges.
const SPLAT: &str = "terrain_splat";
/// The texture cache's names for the four layers the splat map blends.
const LAYERS: [&str; 4] = [
    "terrain_layer0",
    "terrain_layer1",
    "terrain_layer2",
    "terrain_layer3",
];
/// The texture cache's names for the layers' normal maps (#1823). Each
/// says `normal`, so the cache loads it linear (`is_data_map_name`).
const NORMALS: [&str; 4] = [
    "terrain_layer0_normal",
    "terrain_layer1_normal",
    "terrain_layer2_normal",
    "terrain_layer3_normal",
];

/// The texture cache's names for one terrain's maps: the first terrain's
/// are the names above, each one after it the same with `#n` after
/// (#1888), so several terrains share one cache and keep their own splat.
#[derive(Clone, Debug, PartialEq)]
pub(crate) struct TextureNames {
    pub(crate) splat: String,
    layers: [String; 4],
    normals: [String; 4],
}

impl TextureNames {
    /// The names of the `n`-th terrain the feature loaded.
    pub(crate) fn of(n: u32) -> Self {
        let named = |name: &str| match n {
            0 => name.to_string(),
            n => format!("{name}#{n}"),
        };
        Self {
            splat: named(SPLAT),
            layers: LAYERS.map(named),
            normals: NORMALS.map(named),
        }
    }

    /// Every name, for forgetting the textures.
    pub(crate) fn all(&self) -> impl Iterator<Item = &str> {
        std::iter::once(self.splat.as_str())
            .chain(self.layers.iter().map(String::as_str))
            .chain(self.normals.iter().map(String::as_str))
    }
}

impl Default for TextureNames {
    fn default() -> Self {
        Self::of(0)
    }
}

/// Layer textures and normal maps by the file each was loaded from, from
/// the scene's folder (#1889; a scene's terrains all name theirs from
/// there): a range's tiles share one texture a file (#1924), and a streamed
/// tile takes its range's from here, so the frame it comes in decodes no
/// image. Each is the cache's texture under a name of its own
/// (`terrain_kept#n`), so it outlives the terrain that loaded it and is
/// forgotten with the scene's terrains (`TerrainFeature::clear`).
#[derive(Default)]
pub(crate) struct KeptLayers {
    kept: Vec<Kept>,
}

/// One kept texture: how it was loaded, the name the terrain wrote for
/// it, its file's stamp when it was read, and the cache's name for it.
struct Kept {
    map: KeptMap,
    wrote: String,
    stamp: Option<Stamp>,
    held: String,
}

/// How a kept texture was loaded: one terrain's map is another's only when
/// both read it the same way.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum KeptMap {
    /// A layer's colour, one level: a near terrain's.
    Colour,
    /// A layer's colour with its mips: a far ring's (#1890), seen from
    /// kilometres off, where a single level sparkles.
    ColourMips,
    /// A normal map: linear and mipmapped, for every terrain.
    Normal,
}

/// Which kept texture a terrain's load takes in place of reading its file.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Take {
    /// Whatever was kept from the same file, the disk not looked at
    /// (#1889): a streamed tile's or a stand-in's, whose frame waits on no
    /// disk.
    Kept,
    /// Only one whose file has the stamp it was read at (#1924): the
    /// scene's own load, which a rebake runs again, so a layer saved since
    /// is read again (by the first tile; the rest take that).
    Unchanged,
}

impl KeptLayers {
    /// Whether `name` was made the texture kept for `wrote`, loaded as
    /// `map`; with `stamp`, only one read when its file had that stamp.
    fn took(
        kept: Option<&Self>,
        tc: &mut TextureCache,
        name: &str,
        map: KeptMap,
        wrote: &str,
        stamp: Option<Option<Stamp>>,
    ) -> bool {
        let Some(kept) = kept else {
            return false;
        };
        kept.kept
            .iter()
            .find(|k| k.map == map && k.wrote == wrote)
            .filter(|k| stamp.is_none_or(|s| s == k.stamp))
            .is_some_and(|k| tc.alias(name, &k.held))
    }

    /// The texture just loaded as `name` for `wrote` (its file at
    /// `stamp`), kept: in place of the one kept for it before (a file
    /// read again).
    fn keep(
        kept: Option<&mut Self>,
        tc: &mut TextureCache,
        name: &str,
        map: KeptMap,
        wrote: &str,
        stamp: Option<Stamp>,
    ) {
        let Some(kept) = kept else {
            return;
        };
        let at = kept
            .kept
            .iter()
            .position(|k| k.map == map && k.wrote == wrote);
        let held = match at {
            Some(at) => kept.kept[at].held.clone(),
            None => format!("terrain_kept#{}", kept.kept.len()),
        };
        tc.remove_texture(&held);
        // Nothing loaded as `name` leaves an entry whose texture is gone,
        // which no later load takes (`alias` refuses it); entries are never
        // dropped one by one, so `held` names stay apart
        let loaded = tc.alias(&held, name);
        match at {
            Some(at) => kept.kept[at].stamp = stamp,
            None if loaded => kept.kept.push(Kept {
                map,
                wrote: wrote.to_string(),
                stamp,
                held,
            }),
            None => {}
        }
    }

    /// Every texture kept, dropped from `tc`.
    pub(crate) fn forget(&mut self, tc: &mut TextureCache) {
        for k in self.kept.drain(..) {
            tc.remove_texture(&k.held);
        }
    }
}

/// The terrain's chunk draws, the material they share, and the entity it
/// belongs to. Empty until a loader runs; `clear` empties it again.
#[derive(Default)]
pub(crate) struct TerrainRenderer {
    /// Its maps' names in the feature's texture cache (#1888).
    pub(crate) names: TextureNames,
    /// Which of its edges another tile of its range lies beyond (#1888,
    /// `RangeTile::neighbours`): the chunks there hang skirts too.
    pub(crate) beside: u8,
    /// One draw per chunk, its vertices and transform in `buffers` and its
    /// levels' indices in `shapes`. Every loader writes this, through
    /// `upload_chunks`.
    pub(crate) draws: Vec<TerrainDrawCall>,
    /// The buffers every chunk's vertices and transform share (#1948), made
    /// by `begin_chunks` for its grid.
    pub(crate) buffers: Option<ChunkBuffers>,
    /// The splat and layer textures and the terrain uniforms, bound once
    /// for every chunk. The two full loaders write it, through
    /// `upload_material`; a geometry reload keeps it.
    pub(crate) material_bind_group: Option<wgpu::BindGroup>,
    pub(crate) material_buffer: Option<CountedBuffer>,
    /// Chunks the last full load made, for stats (a frame's drawn ones are
    /// its `Terrain` kind's row of `RenderStats::kinds`).
    pub(crate) total_chunks: u32,
    /// The entity the loaded terrain belongs to, so a `style_mask` on it
    /// masks the chunks (#310). Set by `TerrainFeature::set_entity`.
    pub(crate) entity: Option<flint_core::EntityId>,
    /// A far ring (#1890): its layers' colours are loaded with their mips
    /// (seen from kilometres off, a single level sparkles), and it casts
    /// no shadow. Every other terrain is drawn as before. Set from
    /// `TerrainFeature::set_far` by the next put.
    pub(crate) far: bool,
    /// Each distinct triangle list among the chunks, kept once (a terrain's
    /// chunks share one: the same grid, raised differently), with its edges
    /// as a line list once a wireframe view has asked (#1692). A chunk's
    /// `shape` indexes it. `upload_chunks` replaces it.
    pub(crate) shapes: Vec<ChunkShape>,
    /// Chunks along x and z (`TerrainChunk::grid_pos`'s extent), which the
    /// wire's chunk borders read.
    pub(crate) grid: [f32; 2],
    /// Whether a layer asks for more than its colour (#1823): the chunks
    /// then draw through `fs_layered`, else through `fs_main` as before.
    pub(crate) layered: bool,
    /// Each layer's own roughness, `None` the terrain's: what a run-time
    /// material change lays the terrain's under (`set_material`).
    pub(crate) layer_roughness: [Option<f32>; 4],
    /// Its longest triangle's longest edge in plan, metres, at its coarsest
    /// level (#2274): how far a pixel can lie from each of its triangle's
    /// vertices, which the tracked vertex stage's test reaches past. Made
    /// by `begin_chunks`.
    pub(crate) edge: f32,
    /// Distance LOD (#1822): the metres within which a chunk draws whole,
    /// its half level out to twice that, its quarter past; 0 is off.
    /// `upload_chunks` reads it.
    pub(crate) lod_distance: f32,
    /// The levels a chunk has (each the same), which an item's number
    /// counts by: chunk `n`'s level `l` is item `n * stride + l`.
    pub(crate) stride: u32,
    /// The level each chunk was last drawn at (#1861), by the camera
    /// `TerrainFeature::camera` saw last; `None` before its first frame.
    /// The next frame's bands hold it past its switch by the margin.
    /// `upload_chunks` forgets it.
    pub(crate) drawn: Vec<Option<u8>>,
    /// `drawn` as `prepare` read it: what this frame's bands are held by,
    /// so every camera of the frame asks the switch the core was handed.
    pub(crate) held: Vec<Option<u8>>,
    /// Its chunks' box in world x and z, worked out by the first track sync
    /// that sees it (#1987).
    pub(crate) bounds: Option<([f32; 2], [f32; 2])>,
    /// Its page table and group 3 once a track lies over it (#1987): from
    /// then it draws through the tracked stages.
    pub(crate) tracks: Option<super::tracks::TerrainTracks>,
    /// Whether a track sync has handed it the pages already over it.
    pub(crate) tracks_seen: bool,
    /// The atlas its group 3 was made over (`TrackGpu`'s generation).
    pub(crate) tracks_atlas: u64,
    /// A streamed tile's stand-in (#1893), not the tile: the track sync
    /// tells one from the other, which share an entity (#2272).
    pub(crate) stand_in: bool,
}

impl TerrainRenderer {
    /// Its chunks' box in world x and z: `None` with no chunk.
    pub(crate) fn footprint(&self) -> Option<([f32; 2], [f32; 2])> {
        let mut draws = self.draws.iter();
        let first = draws.next()?;
        let mut min = [first.aabb_min[0], first.aabb_min[2]];
        let mut max = [first.aabb_max[0], first.aabb_max[2]];
        for d in draws {
            min = [min[0].min(d.aabb_min[0]), min[1].min(d.aabb_min[2])];
            max = [max[0].max(d.aabb_max[0]), max[1].max(d.aabb_max[2])];
        }
        Some((min, max))
    }

    /// Whether the track page `key` (pages `metres` a side) is in its table's
    /// span.
    pub(crate) fn covers(&self, key: flint_geometry::tracks::PageKey, metres: f32) -> bool {
        self.takes_tracks()
            && self.bounds.is_some_and(|(min, max)| {
                let [lo, hi] = super::tracks::span(min, max, metres);
                (lo[0]..=hi[0]).contains(&key[0]) && (lo[1]..=hi[1]).contains(&key[1])
            })
    }

    /// Whether its chunk `n` draws through the tracked stages: a page lies
    /// near enough to show on it (#2274).
    pub(crate) fn tracked(&self, n: usize) -> bool {
        self.tracks.as_ref().is_some_and(|t| t.near(n))
    }

    /// Whether it draws tracks: ground with chunks, a tile or a stand-in
    /// (#2272), not a far ring. The ring stands round the ground, where
    /// nothing with a collider presses a track, and its footprint is the
    /// whole ring, hole and all: a table over the Range's would be 126 million
    /// pages for none.
    pub(crate) fn takes_tracks(&self) -> bool {
        !self.far && !self.draws.is_empty()
    }

    /// Its page table gone, and with it the tracked stages: it draws as
    /// before any track, and the next sync that is handed it gives it every
    /// page over it again.
    pub(crate) fn forget_tracks(&mut self) {
        self.tracks = None;
        self.tracks_seen = false;
    }
}

/// A chunk's longest triangle edge in plan (x and z), metres.
fn longest_edge(chunk: &flint_geometry::terrain_chunk::TerrainChunk) -> f32 {
    let p = &chunk.positions;
    let plan = |a: u32, b: u32| {
        let (a, b) = (p[a as usize], p[b as usize]);
        ((a[0] - b[0]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
    };
    chunk
        .indices
        .as_chunks::<3>()
        .0
        .iter()
        .filter(|t| t.iter().all(|&i| (i as usize) < p.len()))
        .map(|t| plan(t[0], t[1]).max(plan(t[1], t[2])).max(plan(t[2], t[0])))
        .fold(0.0, f32::max)
}

/// One triangle list the terrain's chunks are drawn with, and its edges.
pub(crate) struct ChunkShape {
    triangles: Vec<u32>,
    /// A distance-LOD level's key (#1822), and the index buffer every
    /// chunk drawing the shape shares (a keyed one's made with it, a
    /// chunk's own list's by the first chunk that draws it, #1948).
    key: Option<(usize, u8)>,
    buffer: Option<Arc<CountedBuffer>>,
    /// The triangles' edges, each once, as a line list: made the first
    /// frame a wireframe view draws the terrain (`ensure_wires`).
    pub(crate) wire: Option<(CountedBuffer, u32)>,
}

impl TerrainRenderer {
    /// Load terrain chunks and create GPU resources for terrain rendering.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load_terrain(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tp: &TerrainPipeline,
        tc: &mut TextureCache,
        transform_layout: &wgpu::BindGroupLayout,
        scope: &AssetScope,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: TerrainSplat<'_>,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        scene_dir: &Path,
        kept: Option<&mut KeptLayers>,
    ) {
        self.load_material(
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
            kept,
            Take::Unchanged,
        );
        self.total_chunks = chunks.len() as u32;
        self.upload_chunks(device, queue, transform_layout, chunks, transform);

        tracing::info!(
            "Loaded {} terrain chunks ({} draw calls)",
            chunks.len(),
            self.draws.len()
        );
    }

    /// The terrain's maps into the cache and its material made from them:
    /// [`load_terrain`](Self::load_terrain) but the chunks. With `kept`, a
    /// layer or normal map some terrain of the scene already loaded from
    /// the same file, the same way, is that texture again (a
    /// [`TextureCache::alias`]: no decode and no upload), and one loaded
    /// now is kept there for the next: a range's tiles hold one texture a
    /// file (#1924). `take` says which kept one does: any (a streamed tile,
    /// #1889: no file search on the frame either), or only one whose file
    /// is as it was read (the scene's bind and a rebake).
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load_material(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tp: &TerrainPipeline,
        tc: &mut TextureCache,
        scope: &AssetScope,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        splat: TerrainSplat<'_>,
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        scene_dir: &Path,
        mut kept: Option<&mut KeptLayers>,
        take: Take,
    ) {
        // A terrain loaded again (its recipe rebaked, #1697, or another
        // scene's) takes its own maps, not the cache's last ones
        for name in self.names.all() {
            tc.remove_texture(name);
        }

        // The splat map and the layers are paths the scene names: found by
        // the project's one search (`AssetKind::Files`, ADR 0114), and a
        // missing one is a warning listing every path tried.
        let find = |what: &str, name: &str| -> Option<std::path::PathBuf> {
            scope
                .project
                .resolve(flint_core::project::AssetKind::Files, name, scene_dir)
                .map_err(|not_found| tracing::warn!("{what}: {not_found}"))
                .ok()
        };

        match splat {
            TerrainSplat::None | TerrainSplat::File("") => {}
            TerrainSplat::File(name) => {
                if let Some(path) = find("terrain splat map", name) {
                    let _ =
                        tc.load_file_as(device, queue, &self.names.splat, &path, MapKind::Weights);
                }
            }
            TerrainSplat::Pixels {
                rgba,
                width,
                height,
            } => {
                let splat = &self.names.splat;
                if let Err(e) =
                    tc.upload_rgba(device, queue, splat, width, height, rgba, MapKind::Weights)
                {
                    tracing::warn!("terrain splat map: {e}");
                }
            }
            TerrainSplat::Reserved { width, height } => {
                if let Err(e) =
                    tc.reserve_rgba(device, &self.names.splat, width, height, MapKind::Weights)
                {
                    tracing::warn!("terrain splat map: {e}");
                }
            }
        }
        // A far ring's colours with their mips (#1890): not the single
        // level a near tile draws, so kept apart from those
        let colour = if self.far {
            KeptMap::ColourMips
        } else {
            KeptMap::Colour
        };
        // The normal maps with their mips: ripples seen down a long slope
        // would sparkle from a single level
        let maps = self
            .names
            .layers
            .iter()
            .zip(layer_paths.iter())
            .map(|(name, wrote)| (name, wrote, colour, "terrain layer texture"))
            .chain(
                self.names
                    .normals
                    .iter()
                    .zip(surfaces.iter().map(|s| &s.normal))
                    .map(|(name, wrote)| {
                        (name, wrote, KeptMap::Normal, "terrain layer normal map")
                    }),
            );
        for (name, wrote, map, what) in maps {
            if wrote.is_empty()
                || (take == Take::Kept
                    && KeptLayers::took(kept.as_deref(), tc, name, map, wrote, None))
            {
                continue;
            }
            let Some(path) = find(what, wrote) else {
                continue;
            };
            // One texture a file for every tile of a range (#1924), read
            // again once the file changes (a rebake after a save)
            let stamp = file_watch::stamp(&path);
            if KeptLayers::took(kept.as_deref(), tc, name, map, wrote, Some(stamp)) {
                continue;
            }
            let loaded = match map {
                KeptMap::Colour => tc.load_file(device, queue, name, &path),
                KeptMap::ColourMips | KeptMap::Normal => {
                    tc.load_file_mipmapped(device, queue, name, &path)
                }
            };
            if let Err(e) = loaded {
                tracing::warn!("{what}: {e}");
            }
            KeptLayers::keep(kept.as_deref_mut(), tc, name, map, wrote, stamp);
        }

        self.upload_material(device, tp, tc, texture_tile, metallic, roughness, surfaces);
    }

    /// Load terrain from raw data (heightmap-generated chunks + raw splat RGBA).
    /// Like `load_terrain()` but accepts raw splat data instead of a file path.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn load_terrain_from_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tp: &TerrainPipeline,
        tc: &mut TextureCache,
        transform_layout: &wgpu::BindGroupLayout,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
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
        let splat = &self.names.splat;
        tc.remove_texture(splat);
        let _ = tc.upload_rgba(
            device,
            queue,
            splat,
            splat_res,
            splat_res,
            splat_data,
            MapKind::Weights,
        );
        self.reload_material_from_data(
            device,
            queue,
            tp,
            tc,
            [texture_tile, metallic, roughness],
            layer_paths,
            surfaces,
            spec_dir,
        );
        self.total_chunks = chunks.len() as u32;
        self.upload_chunks(device, queue, transform_layout, chunks, transform);
    }

    /// The layers' colours and normal maps read again from `spec_dir` and
    /// the material rebuilt (#1855), the splat map and the chunks kept: the
    /// terrain editor's edit of a layer's file. `pbr` is the terrain's
    /// `texture_tile`, `metallic` and `roughness`.
    #[allow(clippy::too_many_arguments)]
    pub(crate) fn reload_material_from_data(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        tp: &TerrainPipeline,
        tc: &mut TextureCache,
        pbr: [f32; 3],
        layer_paths: &[String; 4],
        surfaces: &[LayerSurface; 4],
        spec_dir: &Path,
    ) {
        for (name, layer_path) in self.names.layers.iter().zip(layer_paths) {
            tc.remove_texture(name);
            if !layer_path.is_empty() {
                let path = spec_dir.join(layer_path);
                if vfs::exists(&path) {
                    let _ = tc.load_file(device, queue, name, &path);
                }
            }
        }
        for (name, surface) in self.names.normals.iter().zip(surfaces) {
            tc.remove_texture(name);
            if !surface.normal.is_empty() {
                let path = spec_dir.join(&surface.normal);
                if vfs::exists(&path) {
                    let _ = tc.load_file_mipmapped(device, queue, name, &path);
                }
            }
        }
        let [texture_tile, metallic, roughness] = pbr;
        self.upload_material(device, tp, tc, texture_tile, metallic, roughness, surfaces);
    }

    /// Reload only the terrain geometry (vertex/index buffers) without rebuilding
    /// the material bind group. Used for brush sculpting where only the mesh changes.
    pub(crate) fn reload_terrain_geometry(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        transform_layout: &wgpu::BindGroupLayout,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
    ) {
        self.upload_chunks(device, queue, transform_layout, chunks, transform);
    }

    /// The material every chunk shares: the terrain uniforms and the splat
    /// and layer textures as the cache holds them, a missing one drawn
    /// white (a missing normal map flat, and its flag left off). Replaces
    /// the material buffer and bind group.
    #[allow(clippy::too_many_arguments)]
    fn upload_material(
        &mut self,
        device: &wgpu::Device,
        pipeline: &TerrainPipeline,
        textures: &TextureCache,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        surfaces: &[LayerSurface; 4],
    ) {
        let uniforms = self.uniforms(textures, texture_tile, metallic, roughness, surfaces);
        let buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some("Terrain Uniform Buffer"),
            contents: bytemuck::cast_slice(&[uniforms]),
            usage: wgpu::BufferUsages::UNIFORM | wgpu::BufferUsages::COPY_DST,
        });

        // Binding 0 is the uniforms; then each texture is a view and a
        // sampler, the splat map's at 1 and 2, layer i's at 3 + 2i and 4 + 2i.
        let texture = |name: &str| textures.get(name).unwrap_or(&textures.default_white);
        let mut entries = vec![wgpu::BindGroupEntry {
            binding: 0,
            resource: buffer.as_entire_binding(),
        }];
        for (i, tex) in std::iter::once(self.names.splat.as_str())
            .chain(self.names.layers.iter().map(String::as_str))
            .map(texture)
            .enumerate()
        {
            let binding = 1 + 2 * i as u32;
            entries.push(wgpu::BindGroupEntry {
                binding,
                resource: wgpu::BindingResource::TextureView(&tex.view),
            });
            entries.push(wgpu::BindGroupEntry {
                binding: binding + 1,
                resource: wgpu::BindingResource::Sampler(&tex.sampler),
            });
        }
        // The normal maps (#1823), a missing one flat; their one sampler is
        // the first loaded one's (each is made alike: repeating, mipmapped)
        let normal = |name: &str| textures.get(name).unwrap_or(&textures.default_normal);
        for (i, name) in self.names.normals.iter().enumerate() {
            entries.push(wgpu::BindGroupEntry {
                binding: normal_binding(i as u32),
                resource: wgpu::BindingResource::TextureView(&normal(name).view),
            });
        }
        let sampler = self
            .names
            .normals
            .iter()
            .find_map(|name| textures.get(name))
            .unwrap_or(&textures.default_normal);
        entries.push(wgpu::BindGroupEntry {
            binding: NORMAL_SAMPLER,
            resource: wgpu::BindingResource::Sampler(&sampler.sampler),
        });
        let bind_group = device.create_bind_group_counted(&wgpu::BindGroupDescriptor {
            layout: &pipeline.material_bind_group_layout,
            entries: &entries,
            label: Some("Terrain Material Bind Group"),
        });

        self.material_buffer = Some(buffer);
        self.material_bind_group = Some(bind_group);
    }

    /// The uniforms of `surfaces` over the terrain's `texture_tile`,
    /// `metallic` and `roughness`, a layer's normal flag set where its map
    /// is in `textures`; whether the terrain is layered and its layers'
    /// own roughness are taken from them.
    fn uniforms(
        &mut self,
        textures: &TextureCache,
        texture_tile: f32,
        metallic: f32,
        roughness: f32,
        surfaces: &[LayerSurface; 4],
    ) -> TerrainUniforms {
        self.layered = surfaces.iter().any(|s| !s.is_plain());
        self.layer_roughness = surfaces.each_ref().map(|s| s.roughness);
        let flags = std::array::from_fn(|i| {
            let normal = textures.get(&self.names.normals[i]).is_some();
            (if normal { LAYER_NORMAL } else { 0 })
                | (if surfaces[i].triplanar {
                    LAYER_TRIPLANAR
                } else {
                    0
                })
        });
        TerrainUniforms {
            texture_tile,
            metallic,
            roughness,
            // Tonemapping, the debug view and the chunk grid: written each frame
            frame: TerrainFrameFlags::default(),
            layers: TerrainLayerUniforms {
                roughness: self.layer_roughness(roughness),
                flags,
                sparkle: surfaces.each_ref().map(|s| s.sparkle),
            },
        }
    }

    /// `surfaces` and the terrain's `texture_tile`, `metallic` and
    /// `roughness` (`pbr`) written into the material's uniforms in place
    /// (#1855): a roughness or a triplanar edit, no texture read and no new
    /// buffer or bind group. A normal map's flag follows whether its map is
    /// loaded, so a path edit is [`Self::reload_material_from_data`]'s. The
    /// per-frame flags are left as they are. Nothing before a load.
    pub(crate) fn write_surfaces(
        &mut self,
        queue: &wgpu::Queue,
        textures: &TextureCache,
        pbr: [f32; 3],
        surfaces: &[LayerSurface; 4],
    ) {
        let [texture_tile, metallic, roughness] = pbr;
        let uniforms = self.uniforms(textures, texture_tile, metallic, roughness, surfaces);
        let Some(buf) = &self.material_buffer else {
            return;
        };
        queue.write_buffer_counted(buf, 0, bytemuck::cast_slice(&pbr));
        queue.write_buffer_counted(
            buf,
            std::mem::offset_of!(TerrainUniforms, layers) as u64,
            bytemuck::bytes_of(&uniforms.layers),
        );
    }

    /// Each layer's roughness with the terrain's at `roughness`: a layer's
    /// own where it has one.
    pub(crate) fn layer_roughness(&self, roughness: f32) -> [f32; 4] {
        self.layer_roughness.map(|r| r.unwrap_or(roughness))
    }

    /// One draw per chunk, placed by `transform`: its vertices and
    /// transform at its place in the buffers they share (#1948), its
    /// transform bind group, each level's index buffer (one, the chunk's
    /// triangles, unless `lod_distance` is set: #1822), and its bounds in
    /// the world for culling. Replaces every draw; the material stays.
    pub(crate) fn upload_chunks(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        transform_layout: &wgpu::BindGroupLayout,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
        transform: &Transform,
    ) {
        let grid = self.begin_chunks(device, chunks);
        let lod = self.lod_distance > 0.0;
        for chunk in chunks {
            // With distance LOD, the chunk's levels and the skirts under
            // its inner edges (#1822); without, its own mesh, as before
            let levels = lod.then(|| crate::chunk::chunk_levels_beside(chunk, grid, self.beside));
            self.upload_chunk(
                device,
                queue,
                transform_layout,
                chunk,
                levels.as_ref(),
                transform,
            );
        }
        self.end_chunks();
    }

    /// The draws emptied for `chunks`' grid, which it hands back, and the
    /// buffers its chunks share made (room for each chunk's levels: read
    /// `lod_distance` first): the first of
    /// [`upload_chunks`](Self::upload_chunks)' three parts, which a
    /// streamed tile (#1889) runs a share a frame.
    pub(crate) fn begin_chunks(
        &mut self,
        device: &wgpu::Device,
        chunks: &[flint_geometry::terrain_chunk::TerrainChunk],
    ) -> (u32, u32) {
        // The old chunks' buffers go before the new ones are made.
        self.draws.clear();
        self.shapes.clear();
        self.buffers = None;
        let lod = self.lod_distance > 0.0;
        self.buffers = Some(ChunkBuffers::new(
            device,
            chunks.iter().map(|c| room_for(c.positions.len(), lod)),
        ));
        let extent = |axis: fn(&(u32, u32)) -> u32| {
            chunks
                .iter()
                .map(|c| axis(&c.grid_pos) + 1)
                .max()
                .unwrap_or(1)
        };
        let grid = (extent(|p| p.0), extent(|p| p.1));
        self.grid = [grid.0 as f32, grid.1 as f32];
        // Every chunk is one grid: the first's triangles, times the coarsest
        // step a level takes
        let step = if lod {
            crate::chunk::LOD_STEPS[crate::chunk::LOD_STEPS.len() - 1]
        } else {
            1
        };
        self.edge = chunks.first().map_or(0.0, longest_edge) * step as f32;
        grid
    }

    /// The next chunk's draw, placed by `transform`, its `levels` made
    /// already (with distance LOD; `None` without): the second part. Its
    /// vertices go straight into the queue's staging memory at the chunk's
    /// place (#1948): no buffer of its own and no list to free.
    pub(crate) fn upload_chunk(
        &mut self,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        transform_layout: &wgpu::BindGroupLayout,
        chunk: &flint_geometry::terrain_chunk::TerrainChunk,
        levels: Option<&crate::chunk::ChunkLevels>,
        transform: &Transform,
    ) {
        let model = transform.to_matrix();
        let model_inv_transpose = inverse_transpose(&model);
        let offset = [model[3][0], model[3][1], model[3][2]];
        let (positions, normals, uvs) = match levels {
            Some(l) => (&l.positions, &l.normals, &l.uvs),
            None => (&chunk.positions, &chunk.normals, &chunk.uvs),
        };
        let uniforms = TransformUniforms {
            view_proj: [[0.0; 4]; 4], // Updated per frame
            model,
            model_inv_transpose,
            camera_pos: [0.0; 3],
            _pad: 0.0,
        };
        let buffers = self
            .buffers
            .as_ref()
            .expect("begin_chunks made the chunks' buffers");
        let skirts = Skirts::of(chunk);
        let written = {
            flint_core::scope!("terrain::chunk::write");
            buffers.write(
                device,
                queue,
                transform_layout,
                self.draws.len(),
                positions,
                normals,
                uvs,
                // A skirt's vertices marked (#1922)
                |i| {
                    if skirts.holds(i) {
                        SKIRT_ALPHA
                    } else {
                        1.0
                    }
                },
                &uniforms,
            )
        };

        flint_core::scope!("terrain::chunk::buffers");
        let levels = match levels {
            // A level's triangles are shared by every chunk with the
            // same inner edges, so its buffer is made once a terrain
            Some(l) => l
                .levels
                .iter()
                .enumerate()
                .map(|(n, tris)| {
                    let shape = self.shape_keyed(device, (n, l.inner), tris);
                    ChunkLevel {
                        index_buffer: self.shapes[shape]
                            .buffer
                            .clone()
                            .expect("a keyed shape has its buffer"),
                        index_count: tris.len() as u32,
                        shape,
                    }
                })
                .collect(),
            // Without, its own triangles, which every chunk of a grid
            // shares: one index buffer a distinct list (#1948)
            None => {
                let shape = self.shape_of(&chunk.indices);
                vec![ChunkLevel {
                    index_buffer: self.shape_buffer(device, shape),
                    index_count: chunk.indices.len() as u32,
                    shape,
                }]
            }
        };

        self.draws.push(TerrainDrawCall {
            vertex_buffer: written.vertex_buffer,
            vertex_offset: written.vertex_offset,
            levels,
            transform_bind_group: Arc::new(written.transform_bind_group),
            model,
            model_inv_transpose,
            aabb_min: std::array::from_fn(|k| chunk.aabb_min[k] + offset[k]),
            aabb_max: std::array::from_fn(|k| chunk.aabb_max[k] + offset[k]),
        });
    }

    /// The draws' levels counted and the last frame's levels forgotten:
    /// the third part.
    pub(crate) fn end_chunks(&mut self) {
        self.stride = self.draws.iter().map(|d| d.levels.len()).max().unwrap_or(1) as u32;
        self.drawn = vec![None; self.draws.len()];
        self.held.clear();
    }

    /// The index of `triangles` among the shapes, added if it is new.
    fn shape_of(&mut self, triangles: &[u32]) -> usize {
        if let Some(n) = self.shapes.iter().position(|s| s.triangles == triangles) {
            return n;
        }
        self.shapes.push(ChunkShape {
            triangles: triangles.to_vec(),
            wire: None,
            key: None,
            buffer: None,
        });
        self.shapes.len() - 1
    }

    /// Shape `n`'s index buffer, made the first time a chunk draws it.
    fn shape_buffer(&mut self, device: &wgpu::Device, n: usize) -> Arc<CountedBuffer> {
        let shape = &mut self.shapes[n];
        shape
            .buffer
            .get_or_insert_with(|| {
                Arc::new(
                    device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                        label: Some("Terrain Chunk Index Buffer"),
                        contents: bytemuck::cast_slice(&shape.triangles),
                        usage: wgpu::BufferUsages::INDEX,
                    }),
                )
            })
            .clone()
    }

    /// The shape of a level's triangles by its key (the level, the chunk's
    /// inner edges: what decides the list, #1822), with its index buffer,
    /// both made the first time a chunk has the key. A terrain of 1,024
    /// chunks has at most 27 such lists.
    fn shape_keyed(&mut self, device: &wgpu::Device, key: (usize, u8), triangles: &[u32]) -> usize {
        if let Some(n) = self.shapes.iter().position(|s| s.key == Some(key)) {
            debug_assert!(self.shapes[n].triangles == triangles, "{key:?}");
            return n;
        }
        let buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
            label: Some("Terrain Chunk Level Index Buffer"),
            contents: bytemuck::cast_slice(triangles),
            usage: wgpu::BufferUsages::INDEX,
        });
        self.shapes.push(ChunkShape {
            triangles: triangles.to_vec(),
            wire: None,
            key: Some(key),
            buffer: Some(Arc::new(buffer)),
        });
        self.shapes.len() - 1
    }

    /// Make each shape's edges as a line list, once: what a wireframe view
    /// draws (#1692). A terrain whose chunks share one shape makes one
    /// buffer.
    pub(crate) fn ensure_wires(&mut self, device: &wgpu::Device) {
        for shape in self.shapes.iter_mut().filter(|s| s.wire.is_none()) {
            let lines = flint_render::triangles_to_wireframe_indices(&shape.triangles);
            let buffer = device.create_buffer_init_counted(&wgpu::util::BufferInitDescriptor {
                label: Some("Terrain Chunk Wire Index Buffer"),
                contents: bytemuck::cast_slice(&lines),
                usage: wgpu::BufferUsages::INDEX,
            });
            shape.wire = Some((buffer, lines.len() as u32));
        }
    }

    /// A chunk level's edges, once a wireframe view has made them.
    pub(crate) fn wire_of(&self, level: &ChunkLevel) -> Option<(&wgpu::Buffer, u32)> {
        let (buffer, count) = self.shapes.get(level.shape)?.wire.as_ref()?;
        Some((&**buffer, *count))
    }
}

/// Which of the `count` vertices drawn for `chunk` hang in a skirt
/// (#1922), which `upload_chunk` marks with [`SKIRT_ALPHA`]: the chunk's own
/// `skirts`, and every vertex past the chunk's (its levels' skirts).
#[cfg(test)]
fn skirt_vertices(chunk: &flint_geometry::terrain_chunk::TerrainChunk, count: usize) -> Vec<bool> {
    let skirts = Skirts::of(chunk);
    (0..count).map(|i| skirts.holds(i)).collect()
}

/// A chunk's skirt vertices (#1922), asked a vertex at a time, so a
/// chunk's upload makes no list of its own (#1948): its runs sorted and
/// joined, each answer a binary search. A far ring is one chunk of 650,000
/// vertices with a run at each seam between two of its steps; looking
/// through every run for every vertex took 90-130 ms of the frame a
/// ring's recipe was saved on (#2154).
struct Skirts {
    /// Where the chunk's own vertices end: every vertex past is a skirt's.
    own: usize,
    runs: Vec<std::ops::Range<usize>>,
}

impl Skirts {
    fn of(chunk: &flint_geometry::terrain_chunk::TerrainChunk) -> Self {
        let mut sorted: Vec<std::ops::Range<usize>> = chunk
            .skirts
            .iter()
            .filter(|r| r.start < r.end)
            .map(|r| r.start as usize..r.end as usize)
            .collect();
        sorted.sort_unstable_by_key(|r| r.start);
        let mut runs: Vec<std::ops::Range<usize>> = Vec::with_capacity(sorted.len());
        for run in sorted {
            match runs.last_mut() {
                Some(last) if run.start <= last.end => last.end = last.end.max(run.end),
                _ => runs.push(run),
            }
        }
        Self {
            own: chunk.positions.len(),
            runs,
        }
    }

    /// Whether vertex `i` of the chunk's list (its levels' when it has
    /// them) is a skirt's.
    fn holds(&self, i: usize) -> bool {
        if i >= self.own {
            return true;
        }
        let after = self.runs.partition_point(|r| r.start <= i);
        after > 0 && i < self.runs[after - 1].end
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk's skirt vertices are marked, the ground's never (#1922): a
    /// plain chunk none, a stand-in's its ranges, a chunk's levels every
    /// vertex past its own.
    #[test]
    fn the_skirts_vertices_are_marked_and_the_grounds_are_not() {
        let chunk = |n: usize, skirts: Vec<std::ops::Range<u32>>| {
            flint_geometry::terrain_chunk::TerrainChunk {
                grid_pos: (0, 0),
                positions: vec![[0.0; 3]; n],
                normals: vec![[0.0, 1.0, 0.0]; n],
                uvs: vec![[0.0; 2]; n],
                indices: Vec::new(),
                aabb_min: [0.0; 3],
                aabb_max: [0.0; 3],
                skirts,
            }
        };
        assert_eq!(skirt_vertices(&chunk(3, vec![]), 3), [false; 3]);
        assert_eq!(
            skirt_vertices(&chunk(6, vec![1..2, 4..6]), 6),
            [false, true, false, false, true, true]
        );
        assert_eq!(
            skirt_vertices(&chunk(3, vec![]), 5),
            [false, false, false, true, true]
        );
        // Runs in any order, touching or overlapping, empty ones too
        assert_eq!(
            skirt_vertices(&chunk(9, vec![6..8, 1..3, 2..4, 5..5, 4..5]), 10),
            [false, true, true, true, true, false, true, true, false, true]
        );
    }

    /// A terrain's chunks are one grid raised differently, so they share one
    /// triangle list, kept once: the wireframe views make one edge buffer a
    /// terrain, not one a chunk (#1692).
    #[test]
    fn chunks_with_the_same_triangles_share_one_shape() {
        let mut terrain = TerrainRenderer::default();
        let grid = [0, 1, 2, 0, 2, 3];
        assert_eq!(terrain.shape_of(&grid), 0);
        assert_eq!(terrain.shape_of(&grid), 0);
        assert_eq!(terrain.shape_of(&[0, 2, 1]), 1);
        assert_eq!(terrain.shape_of(&grid), 0);
        assert_eq!(terrain.shapes.len(), 2);
        assert!(
            terrain.shapes.iter().all(|s| s.wire.is_none()),
            "made only when asked"
        );
    }
}
