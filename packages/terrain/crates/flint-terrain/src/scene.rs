//! A scene's terrains, built into a renderer (#1615, the `render` feature).
//!
//! flint-render built a scene's terrain itself inside
//! `SceneRenderer::bind_scene` (#739), which made the kernel's renderer link
//! this crate. It now draws only the plain data it's handed (the chunks'
//! [`TerrainChunk`](crate::TerrainChunk)s, flint-geometry's), and the
//! terrain is built here. Its grass is the grass package's since #1742,
//! grown on the ground this hands back (that package's `[with.terrain]`
//! part, a ground grower), so the terrain names no grass renderer.
//! It is the terrain package's scene binder (#1623,
//! [`crate::player::bind`], `Registry::scene_binder`), which every host that
//! binds a scene runs right after `bind_scene` and before the scene's
//! models: the player, the scene viewer and `flint render`, as they did when
//! the loader was the renderer's. None of them names this crate.
//!
//! Every terrain of the scene is built (#1888; until then only the first):
//! a range's tiles ([`crate::tile`]) side by side, or terrains of their own.
//! What each is made of is [`crate::source`]'s (#1697): its settings and
//! maps from its component over its recipe ([`make_terrain`]), which needs
//! no GPU; this file uploads them ([`build_terrain`]), at the bind and again
//! when the player's subsystem sees the recipe saved.

use crate::render::{TerrainFeature, TerrainSplat};
use crate::source::{make_terrain, MadeTerrain, SplatMap};
use crate::{Terrain, TerrainConfig};
use flint_core::components as comp;
use flint_core::{EntityId, Transform, Vec3};
use flint_ecs::FlintWorld;
use flint_geometry::ground::{GroundTile, SceneGround, SplatWeights};
use flint_render::{BoundScene, SceneRenderer};
use std::path::PathBuf;

/// A terrain [`bind_terrain`] loaded: its entity, what it was generated
/// from, and the generated chunks (whose collider a host with physics
/// registers).
pub struct LoadedTerrain {
    pub entity: EntityId,
    pub name: String,
    pub terrain: Terrain,
    pub config: TerrainConfig,
    /// The heightmap's size in samples, width by depth.
    pub heightmap_size: (u32, u32),
    /// Where it stands: its entity's transform, and a tile's place in its
    /// range (#1888).
    pub offset: [f32; 3],
    /// The recipe it was made from (#1697), as the project's search found
    /// it: what the player's subsystem watches.
    pub spec: Option<PathBuf>,
    /// Its splat map's weights (#1819), which the ground carries.
    pub splat: Option<SplatWeights>,
}

impl LoadedTerrain {
    /// Its tile of the kernel's ground (#1623): what the host is handed,
    /// for physics' heightfield, `terrain_height` and what `flint render`
    /// says.
    pub fn ground(&self) -> GroundTile {
        self.terrain.ground(
            self.entity,
            &self.name,
            &self.config,
            self.offset,
            self.splat.clone(),
        )
    }
}

/// The ground of every terrain loaded, `None` for none.
pub fn ground_of(loaded: &[LoadedTerrain]) -> Option<SceneGround> {
    SceneGround::new(loaded.iter().map(LoadedTerrain::ground))
}

/// The scene's terrains as [`bind_terrain`] finds them (every `terrain`
/// entity that makes: a heightmap, a recipe that reads, a tile its range
/// cuts), made but not uploaded: each one's entity, name and what it is
/// made of, in the world's order. Each one that doesn't make is warned and
/// passed over, as the bind does. A terrain that streams (#1889: its
/// `load_radius`) is made only when `focus` (where the host's camera
/// stands) is within that of it, or when the host doesn't say
/// ([`streams_in_at`]); the subsystem brings in the rest as the camera
/// nears them.
fn scene_terrains(
    world: &FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
) -> Vec<(EntityId, String, MadeTerrain)> {
    let mut made = Vec::new();
    for entity in world.all_entities() {
        // Through the typed view (ADR 0115): a wrong type is reported once
        let view = world.view(entity.id, comp::TERRAIN);
        if !view.exists() {
            continue;
        }
        if !streams_in_at(world, entity.id, project, scene_dir, focus) {
            tracing::debug!(
                "Terrain '{}': past its load radius, left to stream in",
                entity.name
            );
            continue;
        }
        match make_terrain(&view, project, scene_dir) {
            Ok(terrain) => made.push((entity.id, entity.name.clone(), terrain)),
            Err(e) => tracing::warn!("Terrain entity '{}': {e}", entity.name),
        }
    }
    made
}

/// Whether `entity`'s terrain is made at the scene's bind (#1889): always,
/// unless it streams and `focus` is past its load radius. One whose
/// footprint doesn't read is made, so the bind says what is wrong with it.
pub fn streams_in_at(
    world: &FlintWorld,
    entity: EntityId,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
) -> bool {
    let view = world.view(entity, comp::TERRAIN);
    let (Some(radii), Some(focus)) = (crate::stream::Radii::of(&view), focus) else {
        return true;
    };
    let position = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    match crate::source::footprint(&view, project, scene_dir, position) {
        Ok(footprint) => radii.keeps(false, footprint.distance(focus[0], focus[2])),
        Err(_) => true,
    }
}

/// Where `made` stands for `entity`: its transform's position (a terrain is
/// never rotated or scaled), and a tile's offset in its range (#1888).
fn position_of(world: &FlintWorld, entity: EntityId, made: &MadeTerrain) -> [f32; 3] {
    made.position(
        world
            .view(entity, comp::TRANSFORM)
            .vec3("position", [0.0; 3]),
    )
}

/// The scene's ground with no renderer (#1343): the [`SceneGround`]
/// [`bind_terrain`] hands back, made from the same terrains, recipes and
/// transforms and the same generated chunks, but drawn nowhere. What a host
/// that binds no renderer stands its scene on (`flint playtest` without
/// `--render`): physics' heightfields and `terrain_height` are then the
/// player's to the vertex.
pub fn read_ground(
    world: &mut FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
) -> Option<SceneGround> {
    flint_core::scope!("read_terrain_ground");
    let mut tiles = Vec::new();
    for (entity, name, made) in scene_terrains(world, project, scene_dir, focus) {
        // What grows on it, as the bind spawns it (#1825): its trunks stand
        // in a playtest as in a window
        scatter(world, entity, &name, &made, scene_dir);
        let pos = position_of(world, entity, &made);
        let terrain = Terrain::generate_tile(
            &made.heightmap,
            &made.config,
            made.tile.as_ref().map(|t| t.range.clone()),
        );
        tracing::debug!(
            "Terrain '{name}': {}x{} heightmap as ground, with no renderer",
            made.heightmap.width,
            made.heightmap.depth,
        );
        let splat = made.splat.weights(project, scene_dir).unwrap_or_else(|e| {
            tracing::warn!("terrain splat map: {e}");
            None
        });
        tiles.push(terrain.ground(entity, &name, &made.config, pos, splat));
    }
    SceneGround::new(tiles)
}

/// A terrain's `[[scatter]]` placed and spawned as its children
/// ([`crate::scatter`]), and said: a line with each rule's count, a warning
/// for a rule capped and for names already taken. Nothing for a terrain
/// with no recipe or no rule. Its models are looked for from the recipe's
/// folder and the scene's, `scene_dir` (#1880). A tile of a range spawns
/// what the range's rules place on its own area (#1888). Returns the ids
/// spawned.
pub fn scatter(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    scene_dir: &std::path::Path,
) -> Vec<EntityId> {
    let (Some(report), Some(recipe)) = (
        crate::scatter::scatter_made(world, entity, name, made, scene_dir),
        &made.recipe,
    ) else {
        return Vec::new();
    };
    for capped in report.scattered.capped.iter().filter(|c| c.by_limit) {
        tracing::warn!(
            "Terrain '{name}': scatter rule '{}' stopped at {} placements: a terrain places at most {}",
            capped.rule,
            capped.kept,
            crate::scatter::SCATTER_LIMIT
        );
    }
    if let Some(first) = report.spawned.taken_names.first() {
        tracing::warn!(
            "Terrain '{name}': {} scatter placements left out, their names taken (the first: {first})",
            report.spawned.taken_names.len()
        );
    }
    tracing::info!("Terrain '{name}' {}", report.words(&recipe.source.spec));
    report.spawned.ids
}

/// Load every `terrain` entity of `world` into `renderer`: each one's
/// chunks and material, and the entity a `style_mask` on it masks (#310).
/// Files are found by the project's one search (`AssetKind::Files`) from
/// the scene's folder, the scope `bind_scene` gave the renderer, so call it
/// after `bind_scene`, which unloads the last scene's terrains first. A
/// terrain that names its recipe (`spec`, #1697) is baked from it; a tile
/// (#1888) is cut from its range's bake. Their grass grows on the ground
/// [`ground_of`] makes of them (the grass package's, #1742). Empty in a
/// scene with none. A terrain that streams is built only near `focus`
/// (#1889, [`streams_in_at`]).
pub fn bind_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    _bound: &mut BoundScene,
    focus: Option<[f32; 3]>,
) -> Vec<LoadedTerrain> {
    flint_core::scope!("load_terrain");
    let scope = renderer.asset_scope();
    let mut loaded = Vec::new();
    for (entity, name, made) in scene_terrains(world, &scope.project, &scope.scene_dir, focus) {
        // What grows on it (#1825): spawned before the host loads the
        // scene's models, so they draw, and before physics builds, so they
        // stand
        scatter(world, entity, &name, &made, &scope.scene_dir);
        loaded.push(build_terrain(
            renderer, device, queue, world, entity, &name, made,
        ));
    }
    loaded
}

/// Build a terrain made of `made` into `renderer` for `entity`: its chunks
/// and material (in place of the ones `entity` drew before, else beside the
/// terrains loaded) and the style mask's entity. Returns the loaded
/// terrain.
pub fn build_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    entity: EntityId,
    name: &str,
    made: MadeTerrain,
) -> LoadedTerrain {
    let scope = renderer.asset_scope();
    let project = &scope.project;
    let scene_dir = scope.scene_dir.as_path();
    let pos = position_of(world, entity, &made);
    let MadeTerrain {
        config,
        heightmap,
        splat,
        recipe,
        tile,
    } = made;
    let range = tile.map(|t| t.range);
    let beside = range.as_ref().map_or(0, |r| r.neighbours());
    let terrain = Terrain::generate_tile(&heightmap, &config, range);

    let transform = Transform {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        ..Default::default()
    };

    let splat_arg = splat_of(&splat);
    // Into the renderer's terrain feature (#1740); a renderer made without
    // it (a host that hands it no package's features) draws none, and the
    // ground is still the host's
    match renderer.feature_mut::<TerrainFeature>() {
        Some(feature) => {
            // Distance LOD (#1822): the levels and skirts are made at the
            // load, a tile's skirts on the edges it shares with its
            // neighbours too (#1888)
            feature.set_lod_distance(config.lod_distance);
            feature.put(
                device,
                queue,
                &scope,
                entity,
                &terrain.chunks,
                beside,
                &transform,
                config.texture_tile,
                config.metallic,
                config.roughness,
                splat_arg,
                &config.layer_textures,
                &config.layer_surfaces,
                scene_dir,
            );
        }
        None => tracing::warn!(
            "terrain '{name}': this renderer has no terrain feature, so it isn't drawn"
        ),
    }

    // The weights the ground carries (#1819), which its grass grows over
    let weights = splat_pixels(&splat, project, scene_dir);

    let from = recipe
        .as_ref()
        .map(|r| format!(" from {}", r.words()))
        .unwrap_or_default();
    let place = terrain
        .range
        .as_ref()
        .map(|r| {
            format!(
                " (tile [{}, {}] of {} x {})",
                r.tile[0], r.tile[1], r.tiles, r.tiles
            )
        })
        .unwrap_or_default();
    tracing::info!(
        "Loaded terrain '{}'{from}{place}: {}x{} heightmap, {} chunks, {}x{} world units",
        name,
        heightmap.width,
        heightmap.depth,
        terrain.chunks.len(),
        config.width,
        config.depth,
    );
    LoadedTerrain {
        entity,
        name: name.to_string(),
        heightmap_size: (heightmap.width, heightmap.depth),
        terrain,
        config,
        offset: pos,
        spec: recipe.map(|r| r.source.path),
        splat: weights,
    }
}

/// A terrain's splat map as the feature takes it.
pub(crate) fn splat_of(splat: &SplatMap) -> TerrainSplat<'_> {
    match splat {
        SplatMap::None => TerrainSplat::None,
        SplatMap::File(name) => TerrainSplat::File(name),
        SplatMap::Baked(maps) => TerrainSplat::Pixels {
            rgba: &maps.splat,
            width: maps.resolution,
            height: maps.resolution,
        },
        SplatMap::Cut(window) => TerrainSplat::Pixels {
            rgba: &window.rgba,
            width: window.width,
            height: window.height,
        },
    }
}

/// The splat map's weights: the bake's, or the file's; `None` when it has
/// none, and when one doesn't read, which is warned.
fn splat_pixels(
    splat: &SplatMap,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) -> Option<SplatWeights> {
    match splat.weights(project, scene_dir) {
        Ok(weights) => weights,
        Err(e) => {
            tracing::warn!("the terrain's splat map didn't read: {e}");
            None
        }
    }
}
