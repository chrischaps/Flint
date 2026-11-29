//! A scene's terrain, built into a renderer (#1615, the `render` feature).
//!
//! flint-render built a scene's terrain itself inside
//! `SceneRenderer::bind_scene` (#739), which made the kernel's renderer link
//! this crate. It now draws only the plain data it's handed (the chunks'
//! [`TerrainChunk`](crate::TerrainChunk)s and the
//! [`GrassConfig`](crate::GrassConfig), both flint-geometry's), and the
//! terrain is built here. It is the terrain package's scene binder (#1623,
//! [`crate::player::bind`], `Registry::scene_binder`), which every host that
//! binds a scene runs right after `bind_scene` and before the scene's
//! models: the player, the scene viewer and `flint render`, as they did when
//! the loader was the renderer's. None of them names this crate.
//!
//! What the terrain is made of is [`crate::source`]'s (#1697): its settings
//! and maps from its component over its recipe ([`make_terrain`]), which
//! needs no GPU; this file uploads them ([`build_terrain`]), at the bind
//! and again when the player's subsystem sees the recipe saved.

use crate::render::{TerrainFeature, TerrainSplat};
use crate::source::{make_terrain, MadeTerrain, SplatMap};
use crate::{GrassConfig, Heightmap, Terrain, TerrainConfig};
use flint_core::components as comp;
use flint_core::{EntityId, Transform, Vec3};
use flint_ecs::FlintWorld;
use flint_geometry::ground::SplatWeights;
use flint_render::{BoundGrass, BoundScene, SceneRenderer};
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
    /// Where the entity's transform puts it.
    pub offset: [f32; 3],
    /// The recipe it was made from (#1697), as the project's search found
    /// it: what the player's subsystem watches.
    pub spec: Option<PathBuf>,
    /// Its splat map's weights (#1819), which the ground carries.
    pub splat: Option<SplatWeights>,
}

impl LoadedTerrain {
    /// The kernel's ground (#1623): what the host is handed, for physics'
    /// heightfield, `terrain_height` and what `flint render` says.
    pub fn ground(&self) -> flint_geometry::ground::SceneGround {
        self.terrain.ground(
            self.entity,
            &self.name,
            &self.config,
            self.offset,
            self.splat.clone(),
        )
    }
}

/// The scene's first terrain as [`bind_terrain`] finds it (the first
/// `terrain` entity that makes: a heightmap or a recipe that reads), made
/// but not uploaded: its entity, name and what it is made of. Each one that
/// doesn't make is warned and passed over, as the bind does.
fn first_terrain(
    world: &FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) -> Option<(EntityId, String, MadeTerrain)> {
    for entity in world.all_entities() {
        // Through the typed view (ADR 0115): a wrong type is reported once
        let view = world.view(entity.id, comp::TERRAIN);
        if !view.exists() {
            continue;
        }
        match make_terrain(&view, project, scene_dir) {
            Ok(made) => return Some((entity.id, entity.name.clone(), made)),
            Err(e) => tracing::warn!("Terrain entity '{}': {e}", entity.name),
        }
    }
    None
}

/// The scene's ground with no renderer (#1343): the [`SceneGround`]
/// (`flint_geometry::ground::SceneGround`) [`bind_terrain`] hands back, made
/// from the same terrain, recipe and transform and the same generated
/// chunks, but drawn nowhere. What a host that binds no renderer stands its
/// scene on (`flint playtest` without `--render`): physics' heightfield and
/// `terrain_height` are then the player's to the vertex.
pub fn read_ground(
    world: &mut FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) -> Option<flint_geometry::ground::SceneGround> {
    flint_core::scope!("read_terrain_ground");
    let (entity, name, made) = first_terrain(world, project, scene_dir)?;
    // What grows on it, as the bind spawns it (#1825): its trunks stand in
    // a playtest as in a window
    scatter(world, entity, &name, &made);
    let terrain = Terrain::generate(&made.heightmap, &made.config);
    // Only the position: a terrain is never rotated or scaled
    let pos = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    tracing::debug!(
        "Terrain '{name}': {}x{} heightmap as ground, with no renderer",
        made.heightmap.width,
        made.heightmap.depth,
    );
    let splat = made.splat.weights(project, scene_dir).unwrap_or_else(|e| {
        tracing::warn!("terrain splat map: {e}");
        None
    });
    Some(terrain.ground(entity, &name, &made.config, pos, splat))
}

/// A terrain's `[[scatter]]` placed and spawned as its children
/// ([`crate::scatter`]), and said: a line with each rule's count, a warning
/// for a rule capped and for names already taken. Nothing for a terrain
/// with no recipe or no rule. Returns the ids spawned.
pub fn scatter(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
) -> Vec<EntityId> {
    let (Some(report), Some(recipe)) = (
        crate::scatter::scatter_made(world, entity, name, made),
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

/// Load the first `terrain` entity of `world` into `renderer`: its chunks,
/// its material, and its grass when `grass.enabled` and the splat map loads,
/// and mark it as the entity a `style_mask` on it masks (#310). Files are
/// found by the project's one search (`AssetKind::Files`) from the scene's
/// folder, the scope `bind_scene` gave the renderer, so call it after
/// `bind_scene`, which unloads the last scene's terrain and grass first. A
/// terrain that names its recipe (`spec`, #1697) is baked from it.
///
/// One grass field a scene (ADR 0089): a `grass_ground`, which `bind_scene`
/// loaded into `bound.grass`, replaces a terrain's grass, so the terrain's
/// is loaded only when `bound.grass` is empty, and then set there.
pub fn bind_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    bound: &mut BoundScene,
) -> Option<LoadedTerrain> {
    flint_core::scope!("load_terrain");
    let scope = renderer.asset_scope();
    let (entity, name, made) = first_terrain(world, &scope.project, &scope.scene_dir)?;
    // What grows on it (#1825): spawned before the host loads the scene's
    // models, so they draw, and before physics builds, so they stand
    scatter(world, entity, &name, &made);
    if let Some(ground) = &bound.grass {
        if made.grass.enabled {
            tracing::warn!(
                "grass_ground '{}' replaces the terrain's grass",
                ground.entity_name
            );
        }
    }
    let grass_free = bound.grass.is_none();
    let (loaded, grass) = build_terrain(
        renderer, device, queue, world, entity, &name, made, grass_free,
    );
    if grass_free {
        bound.grass = grass;
    }
    Some(loaded)
}

/// Build a terrain made of `made` into `renderer` for `entity`: its chunks
/// and material (replacing a terrain loaded before), the style mask's
/// entity, and, when `grass_free` (no `grass_ground` holds the scene's
/// grass), its grass, or none when it has grass no more. Returns the loaded
/// terrain, and its grass when it loaded.
#[allow(clippy::too_many_arguments)]
pub fn build_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    entity: EntityId,
    name: &str,
    made: MadeTerrain,
    grass_free: bool,
) -> (LoadedTerrain, Option<BoundGrass>) {
    let scope = renderer.asset_scope();
    let project = &scope.project;
    let scene_dir = scope.scene_dir.as_path();
    let MadeTerrain {
        config,
        grass,
        heightmap,
        splat,
        recipe,
    } = made;
    let terrain = Terrain::generate(&heightmap, &config);

    // Only the position: a terrain is never rotated or scaled
    let pos = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    let transform = Transform {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        ..Default::default()
    };

    let splat_arg = match &splat {
        SplatMap::None => TerrainSplat::None,
        SplatMap::File(name) => TerrainSplat::File(name),
        SplatMap::Baked(maps) => TerrainSplat::Pixels {
            rgba: &maps.splat,
            size: maps.resolution,
        },
    };
    // Into the renderer's terrain feature (#1740); a renderer made without
    // it (a host that hands it no package's features) draws none, and the
    // ground is still the host's
    match renderer.feature_mut::<TerrainFeature>() {
        Some(feature) => {
            // Distance LOD (#1822): the levels and skirts are made at the load
            feature.set_lod_distance(config.lod_distance);
            feature.load(
                device,
                queue,
                &scope,
                &terrain.chunks,
                &transform,
                config.texture_tile,
                config.metallic,
                config.roughness,
                splat_arg,
                &config.layer_textures,
                &config.layer_surfaces,
                scene_dir,
            );
            // A style_mask on the terrain entity masks its chunks (#310)
            feature.set_entity(Some(entity));
        }
        None => tracing::warn!(
            "terrain '{name}': this renderer has no terrain feature, so it isn't drawn"
        ),
    }

    // The weights the ground carries (#1819) and the grass grows over
    let weights = splat_pixels(&splat, project, scene_dir, grass_free && grass.enabled);
    let mut bound_grass = None;
    if grass_free {
        if grass.enabled {
            if let Some(w) = &weights {
                load_terrain_grass(renderer, device, queue, &grass, &heightmap, &config, pos, w);
            }
            // The terrain's grass is in only when its splat map loaded
            if renderer.grass_config().is_some() {
                bound_grass = Some(BoundGrass {
                    config: grass,
                    entity_name: name.to_string(),
                    component: comp::TERRAIN,
                });
            }
        } else if renderer.grass_config().is_some() {
            // Its recipe's grass was turned off since the last build
            renderer.unload_grass();
        }
    }

    let from = recipe
        .as_ref()
        .map(|r| format!(" from {}", r.words()))
        .unwrap_or_default();
    tracing::info!(
        "Loaded terrain '{}'{from}: {}x{} heightmap, {} chunks, {}x{} world units",
        name,
        heightmap.width,
        heightmap.depth,
        terrain.chunks.len(),
        config.width,
        config.depth,
    );
    let loaded = LoadedTerrain {
        entity,
        name: name.to_string(),
        heightmap_size: (heightmap.width, heightmap.depth),
        terrain,
        config,
        offset: pos,
        spec: recipe.map(|r| r.source.path),
        splat: weights,
    };
    (loaded, bound_grass)
}

/// Grow the grass of the terrain `entity` after its bind (#1698): a scene
/// whose terrain had `grass.enabled = false` when it loaded, and a script
/// that has just turned it on. `bind_terrain` grew none then, so the blades'
/// buffers and the splat map's mask are made now, as the bind would have.
/// The terrain is read as the bind reads it (#1697: a recipe's settings and
/// its bake, a cache hit, under the component's keys), so a terrain made
/// from its recipe grows over its baked splat. `heightmap` is the bound
/// ground's when the host kept it (the player); without it (a capture) it is
/// read again. True when the grass is in; a splat map that doesn't read is
/// warned, and there is none.
pub fn grow_terrain_grass(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    entity: EntityId,
    grass: &GrassConfig,
    heightmap: Option<&Heightmap>,
) -> bool {
    let view = world.view(entity, comp::TERRAIN);
    let scope = renderer.asset_scope();
    let scene_dir = scope.scene_dir.as_path();
    let names_spec = view.opt_str("spec").is_some_and(|s| !s.is_empty());
    // A terrain from maps with its ground in hand reads no file again
    let (config, splat, read) = match (names_spec, heightmap) {
        (false, Some(_)) => {
            let config = TerrainConfig::from_component(&view);
            let splat = SplatMap::File(config.splat_map_path.clone());
            (config, splat, None)
        }
        _ => match make_terrain(&view, &scope.project, scene_dir) {
            Ok(made) => (made.config, made.splat, Some(made.heightmap)),
            Err(e) => {
                tracing::warn!("Grass turned on, but the terrain didn't load: {e}");
                return false;
            }
        },
    };
    let Some(heightmap) = heightmap.or(read.as_ref()) else {
        return false;
    };
    let pos = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    let Some(weights) = splat_pixels(&splat, &scope.project, scene_dir, true) else {
        return false;
    };
    load_terrain_grass(
        renderer, device, queue, grass, heightmap, &config, pos, &weights,
    );
    renderer.grass_config().is_some()
}

/// The splat map's weights: the bake's, or the file's. When the grass
/// `needs` them, one that doesn't read, or isn't there, is warned.
fn splat_pixels(
    splat: &SplatMap,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    needs: bool,
) -> Option<SplatWeights> {
    match splat.weights(project, scene_dir) {
        Ok(Some(weights)) => Some(weights),
        Ok(None) => {
            if needs {
                tracing::warn!("Grass enabled but the terrain has no splat map");
            }
            None
        }
        Err(e) => {
            if needs {
                tracing::warn!("Grass enabled but the splat map didn't read: {e}");
            }
            None
        }
    }
}

/// The terrain's grass, grown over its splat map's weights.
#[allow(clippy::too_many_arguments)]
fn load_terrain_grass(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    grass: &GrassConfig,
    heightmap: &Heightmap,
    config: &TerrainConfig,
    pos: [f32; 3],
    splat: &SplatWeights,
) {
    renderer.load_grass(
        device,
        queue,
        grass,
        &heightmap.clone_heights(),
        heightmap.width,
        heightmap.depth,
        &splat.rgba,
        splat.width,
        splat.height,
        pos,
        config.width,
        config.depth,
        config.height_scale,
    );
    tracing::info!(
        "Grass enabled: density={}, max_dist={}",
        grass.density,
        grass.max_distance
    );
}
