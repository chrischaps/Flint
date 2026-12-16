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

use crate::far::{far_mesh_around, FarMesh, FarRing, Rim};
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
/// made of, in the world's order, and whether it is a far ring (#1890).
/// Each one that doesn't make is warned and passed over, as the bind does.
/// A terrain that streams (#1889: its `load_radius`) is made only when
/// `focus` (where the host's camera stands) is within that of it, or when
/// the host doesn't say ([`streams_in_at`]); the subsystem brings in the
/// rest as the camera nears them.
fn scene_terrains(
    world: &FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
) -> Vec<(EntityId, String, MadeTerrain, Option<FarRing>)> {
    let mut made = Vec::new();
    for entity in world.all_entities() {
        // Through the typed view (ADR 0115): a wrong type is reported once
        let view = world.view(entity.id, crate::components::TERRAIN);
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
        let far = FarRing::of(&view);
        match make_terrain(&view, project, scene_dir) {
            Ok(terrain) => made.push((entity.id, entity.name.clone(), terrain, far)),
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
    let view = world.view(entity, crate::components::TERRAIN);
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
    read_ground_holding(world, project, scene_dir, focus, false).0
}

/// [`read_ground`], with `hold` leaving each streamed terrain's trees
/// unspawned when there is a `focus` (#2382, [`HeldTrees`]): what the
/// player's ground reader hands its streamer, which spawns those near the
/// camera.
pub(crate) fn read_ground_holding(
    world: &mut FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
    hold: bool,
) -> (Option<SceneGround>, Vec<HeldTrees>) {
    flint_core::scope!("read_terrain_ground");
    let mut tiles = Vec::new();
    let mut stand_ins = Vec::new();
    let mut held = Vec::new();
    for (entity, name, made, far) in scene_terrains(world, project, scene_dir, focus) {
        // A far ring is nobody's ground (#1890)
        if far.is_some() {
            continue;
        }
        // A tile that streams answers by its stand-in once it goes (#2287)
        if streams(world, entity) {
            stand_ins.push(stand_in_ground(
                world, entity, &name, &made, project, scene_dir,
            ));
        }
        // What grows on it, as the bind spawns it (#1825): its trunks stand
        // in a playtest as in a window. A streamed one's are held for the
        // streamer, which spawns those near the camera (#2382)
        let hold = hold && focus.is_some() && streams(world, entity);
        let scattered = scatter_or_hold(world, entity, &name, &made, project, scene_dir, hold);
        if let Some((report, Some(models))) = scattered {
            held.extend(HeldTrees::of(
                world,
                entity,
                &name,
                &made,
                report,
                models,
                &[],
            ));
        }
        // ...and its rock's pieces stand (#1988), drawn nowhere
        rocks(world, entity, &name, &made, None);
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
    // ...and those left to stream in answer by theirs from the start
    let left = left_to_stream(world, project, scene_dir, focus);
    let start = web_time::Instant::now();
    for (entity, name) in &left {
        let view = world.view(*entity, crate::components::TERRAIN);
        match make_terrain(&view, project, scene_dir) {
            Ok(made) => stand_ins.push(stand_in_ground(
                world, *entity, name, &made, project, scene_dir,
            )),
            Err(e) => tracing::warn!("Terrain entity '{name}': {e}"),
        }
    }
    if !left.is_empty() {
        tracing::info!(
            "{} terrain tiles left to stream in read as their stand-ins, made in {:.0} ms",
            left.len(),
            start.elapsed().as_secs_f64() * 1000.0
        );
    }
    (ground_with(tiles, stand_ins), held)
}

/// The ground of `tiles` with `stand_ins` (#2287): `None` for neither. A
/// streamed range whose every tile is out is stand-ins alone.
pub fn ground_with(
    tiles: impl IntoIterator<Item = GroundTile>,
    stand_ins: Vec<GroundTile>,
) -> Option<SceneGround> {
    let ground = SceneGround {
        tiles: tiles.into_iter().map(std::sync::Arc::new).collect(),
        stand_ins: Vec::new(),
    }
    .with_stand_ins(stand_ins);
    (!ground.is_empty()).then_some(ground)
}

/// The streamed terrains (#1889) that `focus` leaves out of the scene's
/// bind: past their load radius. None with no focus, which makes all.
fn left_to_stream(
    world: &FlintWorld,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    focus: Option<[f32; 3]>,
) -> Vec<(EntityId, String)> {
    if focus.is_none() {
        return Vec::new();
    }
    world
        .all_entities()
        .into_iter()
        .filter(|e| streams(world, e.id) && !streams_in_at(world, e.id, project, scene_dir, focus))
        .map(|e| (e.id, e.name))
        .collect()
}

/// `entity`'s stand-in as ground (#2287, [`crate::stand_in::ground`]): what
/// a point on its tile reads while the tile is out.
fn stand_in_ground(
    world: &FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) -> GroundTile {
    // Said already where the tile's own splat is read
    let splat = made.splat.weights(project, scene_dir).ok().flatten();
    crate::stand_in::ground(
        &made.heightmap,
        &made.config,
        made.tile.as_ref().map(|t| &t.range),
        entity,
        name,
        position_of(world, entity, made),
        splat,
    )
}

/// A terrain's `[[scatter]]` placed and spawned as its children
/// ([`crate::scatter`]), and said: a line with each rule's count, a warning
/// for a rule capped and for names already taken. Nothing for a terrain
/// with no recipe or no rule. Its models are looked for from the recipe's
/// folder and the scene's, `scene_dir` (#1880). A tile of a range spawns
/// what the range's rules place on its own area (#1888). Returns what it
/// placed and spawned, which [`impostors`] draws the far trees of.
///
/// The rules test the maps the terrain is drawn with (SkiMountain#10): a
/// `splat_map` the component names is read here, found from `scene_dir` as
/// the renderer finds it, when a rule keeps to a layer.
pub fn scatter(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
) -> Option<crate::scatter::ScatterReport> {
    scatter_or_hold(world, entity, name, made, project, scene_dir, false).map(|(report, _)| report)
}

/// A streamed terrain's trees the bind placed and left unspawned (#2382),
/// for the streamer to spawn by patch near the camera: every placement,
/// with the `model.asset` each would write. A terrain in at the bind used
/// to spawn every tree it placed, and the streamer then took tens of
/// thousands of them away again, 64 a frame.
pub(crate) struct HeldTrees {
    pub entity: EntityId,
    pub name: String,
    pub spec: crate::spec::TerrainSpec,
    pub placements: Vec<crate::scatter::Placement>,
    pub models: crate::scatter::ModelAssets,
    /// The terrain entity's position, which its trees stand from.
    pub origin: [f32; 3],
}

impl HeldTrees {
    /// `report`'s placements for `entity`, none of them spawned. Those
    /// named in `unbaked` (entity names, `<name>__<placement>`: their model
    /// has no impostor) keep their meshes at every distance, as a spawned
    /// tree whose `lod` [`impostors`] takes off does: each is given a copy
    /// of its rule with no `impostor`, so it spawns with no `lod` and its
    /// patch reaches everywhere.
    fn of(
        world: &FlintWorld,
        entity: EntityId,
        name: &str,
        made: &MadeTerrain,
        report: crate::scatter::ScatterReport,
        models: crate::scatter::ModelAssets,
        unbaked: &[String],
    ) -> Option<Self> {
        let mut spec = made.recipe.as_ref()?.source.spec.clone();
        let mut placements = report.scattered.placements;
        if !unbaked.is_empty() {
            let unbaked: std::collections::HashSet<&str> =
                unbaked.iter().map(String::as_str).collect();
            // Each rule's copy with meshes everywhere, made once
            let mut copies: Vec<Option<usize>> = vec![None; spec.scatter.len()];
            for p in &mut placements {
                let entity_name = format!("{name}__{}", p.name);
                if p.rule >= copies.len() || !unbaked.contains(entity_name.as_str()) {
                    continue;
                }
                p.rule = *copies[p.rule].get_or_insert_with(|| {
                    let mut rule = spec.scatter[p.rule].clone();
                    rule.impostor = None;
                    spec.scatter.push(rule);
                    spec.scatter.len() - 1
                });
            }
        }
        Some(Self {
            entity,
            name: name.to_string(),
            spec,
            placements,
            models,
            origin: world
                .view(entity, comp::TRANSFORM)
                .vec3("position", [0.0; 3]),
        })
    }
}

/// [`scatter`], or with `hold` its trees placed and not spawned (#2382):
/// then the report's `spawned` is empty and the models each placement's
/// entity would write come with it.
fn scatter_or_hold(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    project: &flint_core::project::Project,
    scene_dir: &std::path::Path,
    hold: bool,
) -> Option<(
    crate::scatter::ScatterReport,
    Option<crate::scatter::ModelAssets>,
)> {
    let drawn = crate::scatter::drawn_splat(made, project, scene_dir, name);
    let drawn = drawn.as_ref().map(Option::as_ref);
    let recipe = made.recipe.as_ref()?;
    let (report, models) = if hold {
        let start = web_time::Instant::now();
        let scattered = crate::scatter::placed(made, drawn)?;
        let models =
            crate::scatter::ModelAssets::of(&recipe.source.spec, &recipe.source.path, scene_dir);
        let report = crate::scatter::ScatterReport {
            scattered,
            spawned: Default::default(),
            ms: start.elapsed().as_secs_f64() * 1000.0,
        };
        (report, Some(models))
    } else {
        let report = crate::scatter::scatter_made(world, entity, name, made, scene_dir, drawn)?;
        (report, None)
    };
    for capped in report.scattered.capped.iter().filter(|c| c.by_limit) {
        let cards = recipe
            .source
            .spec
            .scatter
            .iter()
            .any(|r| r.name == capped.rule && !r.spawns());
        let (limit, what) = if cards {
            (
                crate::scatter::IMPOSTOR_LIMIT,
                "of trees drawn only as cards",
            )
        } else {
            (crate::scatter::SCATTER_LIMIT, "")
        };
        tracing::warn!(
            "Terrain '{name}': scatter rule '{}' stopped at {} placements: a terrain places at most {limit}{}{what}",
            capped.rule,
            capped.kept,
            if what.is_empty() { "" } else { " " },
        );
    }
    if let Some(first) = report.spawned.taken_names.first() {
        tracing::warn!(
            "Terrain '{name}': {} scatter placements left out, their names taken (the first: {first})",
            report.spawned.taken_names.len()
        );
    }
    tracing::info!("Terrain '{name}' {}", report.words(&recipe.source.spec));
    Some((report, models))
}

/// A terrain's `[[rock]]` set into it (#1988, [`crate::rock`]), spawned as
/// its children and said: a line with each rule's pieces, a warning for a
/// rule that placed nothing and for names taken. A tile spawns the pieces
/// standing on its own area. With `draw` (a host with a renderer), each
/// rule's mesh is uploaded under its entity's `model.asset`; without, the
/// pieces still stand (a playtest's colliders). Nothing for a terrain with
/// no rock.
pub fn rocks(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    draw: Option<(&mut SceneRenderer, &wgpu::Device, &wgpu::Queue)>,
) -> Option<crate::rock::Spawned> {
    rock_parts(world, entity, name, made, draw, true).map(|(spawned, _)| spawned)
}

/// [`rocks`], and the pieces' entities ([`crate::rock::spawn_parts`]).
/// With `pieces` false, the meshes alone: a streamed tile the bind leaves
/// out draws its rock from the load, its colliders coming in with the tile
/// (#2279).
pub fn rock_parts(
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    draw: Option<(&mut SceneRenderer, &wgpu::Device, &wgpu::Queue)>,
    pieces: bool,
) -> Option<(crate::rock::Spawned, Vec<EntityId>)> {
    let recipe = made.recipe.as_ref()?;
    let spec = &recipe.source.spec;
    let rocks = made.rocks.as_ref().filter(|_| !spec.rock.is_empty())?;
    for issue in &rocks.issues {
        tracing::warn!("Terrain '{name}': {issue}");
    }
    flint_core::scope!("terrain::rock_spawn");
    let keep = |c: [f32; 3]| crate::rock::on_its_tile(made, c);
    let (spawned, piece_ids) =
        crate::rock::spawn_parts(world, entity, name, &spec.rock, rocks, &keep, pieces);
    if let Some(first) = spawned.taken_names.first() {
        tracing::warn!(
            "Terrain '{name}': {} rock pieces left out, their names taken (the first: {first})",
            spawned.taken_names.len()
        );
    }
    let counts: Vec<String> = spec
        .rock
        .iter()
        .enumerate()
        .map(|(r, rule)| {
            let roofs = rocks.of_rule(r).filter(|p| p.is_roof()).count();
            match roofs {
                0 => format!("{} {}", rule.name, rocks.of_rule(r).count()),
                n => format!("{} {} ({n} roofs)", rule.name, rocks.of_rule(r).count()),
            }
        })
        .collect();
    let triangles: usize = spawned.meshes.iter().map(|m| m.triangles()).sum();
    let snow: usize = spawned.meshes.iter().map(|m| m.snow.triangles()).sum();
    tracing::info!(
        "Terrain '{name}' rock: {} ({} spawned here, {} meshes, {triangles} triangles, {snow} of them snow)",
        counts.join(", "),
        spawned.pieces,
        spawned.meshes.len()
    );
    if let Some((renderer, device, queue)) = draw {
        upload_rock_meshes(renderer, device, queue, &spawned.meshes);
    }
    Some((spawned, piece_ids))
}

/// Each rule's rock mesh uploaded under its name (its entity's
/// `model.asset`): the rock textured by its beds, the snow on its ledges
/// its own part ([`upload_rock`], #2281); one already there of that name
/// (a rebake's) is replaced. The rock's textures are made the first time.
pub fn upload_rock_meshes(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    meshes: &[crate::rock::RockMesh],
) {
    if meshes.is_empty() {
        return;
    }
    let mean = rock_textures(renderer, device, queue);
    for mesh in meshes {
        upload_rock(renderer, device, mesh, mean);
    }
}

/// The rock's textures (#2281), by name: its face's colour and normal map.
const ROCK_FACE: &str = "terrain_rock#face";
const ROCK_NORMAL: &str = "terrain_rock#face_normal";

/// What the face's colour averages to, once it has been made.
static ROCK_MEAN: std::sync::OnceLock<[f32; 3]> = std::sync::OnceLock::new();

/// The rock's textures in the renderer's cache, every mip level: made on
/// the CPU the first time a renderer draws rock (about a tenth of a second)
/// and found there by a rebake. The face's colour is a multiplier, so this
/// returns what it averages to (linear RGB), which a rule's colour is
/// divided by: the colour is what the rock reads as from afar.
fn rock_textures(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
) -> [f32; 3] {
    use flint_pixels::rock;
    let cached = [ROCK_FACE, ROCK_NORMAL]
        .iter()
        .all(|name| renderer.has_texture(name));
    if let (true, Some(mean)) = (cached, ROCK_MEAN.get()) {
        return *mean;
    }
    flint_core::scope!("terrain::rock_textures");
    let face = rock::rock_face();
    let n = rock::ROCK_TEXELS;
    renderer.remove_texture(ROCK_FACE);
    renderer.remove_texture(ROCK_NORMAL);
    renderer.load_texture_rgba_mipmapped(device, queue, ROCK_FACE, n, n, face.albedo, false);
    renderer.load_texture_rgba_mipmapped(device, queue, ROCK_NORMAL, n, n, face.normal, true);
    *ROCK_MEAN.get_or_init(|| face.mean)
}

/// A rule's rock mesh uploaded under its name: the rock textured, its
/// colour divided by the face's `mean`; the snow on its ledges opaque and
/// untextured, its edge its own geometry's.
fn upload_rock(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    mesh: &crate::rock::RockMesh,
    mean: [f32; 3],
) {
    use flint_pixels::rock::ROCK_METRES;
    let vertices = |part: &crate::rock::MeshPart,
                    metres: f32,
                    divide: [f32; 3]|
     -> Vec<flint_render::Vertex> {
        (0..part.positions.len())
            .map(|i| {
                let c = part.colors[i];
                flint_render::Vertex {
                    position: part.positions[i],
                    normal: part.normals[i],
                    color: [c[0] / divide[0], c[1] / divide[1], c[2] / divide[2], c[3]],
                    uv: [part.uvs[i][0] / metres, part.uvs[i][1] / metres],
                }
            })
            .collect()
    };
    let indices =
        |part: &crate::rock::MeshPart| (0..part.positions.len() as u32).collect::<Vec<u32>>();
    let mut parts = vec![(
        vertices(&mesh.rock, ROCK_METRES, mean.map(|m| m.max(1e-3))),
        indices(&mesh.rock),
        flint_import::ImportedMaterial {
            name: format!("{}#rock", mesh.name),
            roughness: mesh.roughness,
            metallic: 0.0,
            use_vertex_color: true,
            base_color_texture: Some(ROCK_FACE.to_string()),
            normal_texture: Some(ROCK_NORMAL.to_string()),
            ..Default::default()
        },
    )];
    if !mesh.snow.positions.is_empty() {
        parts.push((
            vertices(&mesh.snow, 1.0, [1.0; 3]),
            indices(&mesh.snow),
            flint_import::ImportedMaterial {
                name: format!("{}#snow", mesh.name),
                roughness: 0.75,
                metallic: 0.0,
                use_vertex_color: true,
                ..Default::default()
            },
        ));
    }
    renderer.load_procedural_mesh_parts(device, &mesh.name, parts);
}

/// The far trees of a terrain's scatter (#1892): each model a rule with an
/// `impostor` places, baked into its atlas ([`impostor::bake::atlas_of`],
/// kept on the disk by the model's bytes) and handed to the renderer's
/// impostor feature with every one of its placements (`placed`), in the
/// world where the terrain at `entity` stands. A streamed tile's are
/// handed over at the scene's bind whether or not it is in (#1893), so its
/// far trees stand while it is out, and its meshes hand over to them as
/// they come and go. A model that can't be baked
/// (not a file the scene's search finds, a file with no triangles) is
/// warned, and its trees keep their meshes at every distance: their `lod`
/// is taken off. Replaces the impostors this terrain drew before; another
/// terrain's (a scene may hold several, #1888) stay.
///
/// A far ring's (`far`, #1944, [`crate::scatter::far_placed`]) are every
/// rule's trees as cards alone, whatever its `impostor` says, casting no
/// shadow, as the ring casts none.
///
/// **Forest tiles** (#1936): a rule whose `impostor.tile` is over 0 gives
/// its kind a canopy past that distance ([`crate::render::impostor::canopy`]):
/// on a ground from its own trees, on a far ring from the forest its recipe
/// would grow (`far`'s [`FarCanopy`]), so the ring's hillsides need no
/// placement past its cards' cut ([`crate::scatter::far_cut`]).
#[allow(clippy::too_many_arguments)]
pub fn impostors(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    placed: Option<&crate::scatter::Scattered>,
    scope: &flint_core::project::AssetScope,
    far: Option<&FarCanopy>,
) {
    impostors_unbaked(
        renderer, device, queue, world, entity, name, made, placed, scope, far,
    );
}

/// [`impostors`], and the entity names of the trees whose model couldn't
/// be baked, which keep their meshes (#2382: a tree the bind held back
/// isn't spawned yet for [`put_impostors`] to take its `lod` off).
#[allow(clippy::too_many_arguments)]
fn impostors_unbaked(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: &MadeTerrain,
    placed: Option<&crate::scatter::Scattered>,
    scope: &flint_core::project::AssetScope,
    far: Option<&FarCanopy>,
) -> Vec<String> {
    if renderer
        .feature::<crate::render::impostor::ImpostorFeature>()
        .is_none()
    {
        return Vec::new();
    }
    let at = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    let cards = impostors_made(name, made, placed, at, scope, far);
    let unbaked = cards
        .as_ref()
        .map(|c| c.unbaked.clone())
        .unwrap_or_default();
    put_impostors(renderer, device, queue, world, entity, cards);
    unbaked
}

/// The far trees [`impostors`] hands the renderer, made with no GPU and no
/// world (#2154: the recipe watch makes a far ring's on its thread): each
/// kind ready to upload, and the trees whose model couldn't be baked,
/// which keep their meshes.
pub struct ImpostorsMade {
    ready: Vec<crate::render::impostor::ImpostorKind>,
    /// Entity names of the trees whose `lod` comes off.
    unbaked: Vec<String>,
    name: String,
    start: web_time::Instant,
}

/// [`impostors`]' work before the GPU, for the terrain `name` standing at
/// `at` (its entity's transform): `None` when it has none to hand over.
pub fn impostors_made(
    name: &str,
    made: &MadeTerrain,
    placed: Option<&crate::scatter::Scattered>,
    at: [f32; 3],
    scope: &flint_core::project::AssetScope,
    far: Option<&FarCanopy>,
) -> Option<ImpostorsMade> {
    use crate::render::impostor::{self, ImpostorInstance, ImpostorKind};
    let recipe = made.recipe.as_ref()?;
    let ring = far.is_some();
    let spec = &recipe.source.spec;
    if !ring && (placed.is_none() || spec.scatter.iter().all(|r| r.impostor.is_none())) {
        return None;
    }
    flint_core::scope!("terrain::impostors");
    let start = web_time::Instant::now();
    let models = crate::scatter::ModelAssets::of(spec, &recipe.source.path, &scope.scene_dir);
    // Each model's trees, by its forest tiles' distance and the thinning
    // its canopy follows, in the placements' order
    let mut kinds: Vec<KindGroup> = Vec::new();
    // A ring's canopy needs its kind whether or not a card stands
    if ring {
        for rule in spec
            .scatter
            .iter()
            .filter(|r| r.impostor.is_some_and(|i| i.tile > 0.0))
        {
            for (model, _) in rule.choices() {
                KindGroup::of(&mut kinds, models.get(model), rule);
            }
        }
    }
    for p in placed.map_or(&[][..], |p| &p.placements[..]) {
        let Some(rule) = spec.scatter.get(p.rule) else {
            continue;
        };
        let imp = match rule.impostor {
            Some(imp) => imp,
            None if ring => crate::spec::ScatterImpostor::default(),
            None => continue,
        };
        let band = if imp.mesh && !ring {
            // A fade of 0 is a cut at `distance` (the mesh's draw distance):
            // a band a millimetre wide, since one of no width hands nothing
            // over (lod_fade.wgsl)
            [imp.distance, imp.distance + imp.fade.max(1e-3)]
        } else {
            impostor::ALWAYS
        };
        let origin = [
            at[0] + p.position[0],
            at[1] + p.position[1],
            at[2] + p.position[2],
        ];
        // A tree's rank is its name's, so it keeps it while the forest
        // round it changes
        let rank = crate::scatter::rank_of(&p.name);
        let tree = ImpostorInstance::new(origin, p.scale, p.yaw, band).thinned(rank, imp.thin);
        let i = KindGroup::of(&mut kinds, models.get(&p.model), rule);
        kinds[i].trees.push(tree);
        kinds[i].names.push(format!("{name}__{}", p.name));
    }
    let config = flint_render::model_loader::ModelLoadConfig {
        project: scope.project.clone(),
        scene_dir: scope.scene_dir.clone(),
        overrides: Default::default(),
        asked_first: Vec::new(),
    };
    let cache = crate::source::cache_dir(&scope.project, &scope.scene_dir);
    // Each model baked once, whatever kinds it makes
    let mut atlases: Vec<(String, Result<impostor::bake::Atlas, String>)> = Vec::new();
    let mut ready = Vec::new();
    let mut unbaked = Vec::new();
    for kind in kinds {
        let asset = kind.asset.clone();
        if !atlases.iter().any(|(a, _)| *a == asset) {
            let atlas = flint_render::model_loader::resolve_model_path(&config, &asset)
                .map_err(|missing| config.not_found_text(&missing))
                .and_then(|path| impostor::bake::atlas_of(&path, cache.as_deref()));
            atlases.push((asset.clone(), atlas));
        }
        let Some((_, atlas)) = atlases.iter().find(|(a, _)| *a == asset) else {
            continue;
        };
        match atlas {
            Ok(atlas) => {
                let canopy = kind_canopy(&kind, atlas, made, &models, far);
                if ring {
                    tracing::info!(
                        "Far ring '{name}': {} trees of '{asset}' drawn as cards{}",
                        kind.trees.len(),
                        tiles_words(&canopy)
                    );
                } else {
                    tracing::info!(
                        "Terrain '{name}': {} trees of '{asset}' drawn as impostors past their distance{}",
                        kind.trees.len(),
                        tiles_words(&canopy)
                    );
                }
                ready.push(ImpostorKind {
                    model: asset,
                    atlas: atlas.clone(),
                    trees: kind.trees,
                    far: ring,
                    canopy,
                });
            }
            Err(why) => {
                tracing::warn!(
                    "Terrain '{name}': '{asset}' has no impostor ({why}); its trees are meshes at every distance"
                );
                unbaked.extend(kind.names);
            }
        }
    }
    Some(ImpostorsMade {
        ready,
        unbaked,
        name: name.to_string(),
        start,
    })
}

/// [`impostors`]' upload: the terrain at `entity`'s far trees in place of
/// the ones it drew (none with `cards` `None`), and the `lod` taken off
/// trees that keep their meshes.
pub fn put_impostors(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    entity: EntityId,
    cards: Option<ImpostorsMade>,
) {
    use crate::render::impostor::ImpostorFeature;
    let Some(feature) = renderer.feature_mut::<ImpostorFeature>() else {
        return;
    };
    feature.forget(entity);
    let Some(cards) = cards else {
        return;
    };
    for n in &cards.unbaked {
        if let Some(id) = world.get_id(n) {
            let _ = world.remove_component(id, "lod");
        }
    }
    feature.add_kinds(device, queue, entity, cards.ready);
    tracing::debug!(
        "Terrain '{}': impostors ready in {:.0} ms",
        cards.name,
        cards.start.elapsed().as_secs_f64() * 1000.0
    );
}

/// One kind of [`impostors`] gathered: a model's trees of one forest-tile
/// distance and thinning, the spacing its first rule throws them at, and
/// the trees' entity names.
struct KindGroup {
    asset: String,
    tile: f32,
    thin: f32,
    spacing: f32,
    trees: Vec<crate::render::impostor::ImpostorInstance>,
    names: Vec<String>,
}

impl KindGroup {
    /// The index in `kinds` of `asset`'s kind under `rule`, added if new.
    fn of(kinds: &mut Vec<KindGroup>, asset: &str, rule: &crate::spec::ScatterRule) -> usize {
        let imp = rule.impostor.unwrap_or_default();
        let tile = imp.tile.max(0.0);
        if let Some(i) = kinds
            .iter()
            .position(|k| k.asset == asset && k.tile == tile && k.thin == imp.thin)
        {
            return i;
        }
        kinds.push(KindGroup {
            asset: asset.to_string(),
            tile,
            thin: imp.thin,
            spacing: rule.spacing,
            trees: Vec::new(),
            names: Vec::new(),
        });
        kinds.len() - 1
    }
}

/// What a far ring's canopy reads (#1936): the ground it stands round, as
/// its forest was placed on, and the ring's corner in the world.
pub struct FarCanopy<'a> {
    pub ground: Option<&'a crate::scatter::FarGround<'a>>,
    pub pos: [f32; 3],
}

fn tiles_words(canopy: &Option<crate::render::impostor::KindCanopy>) -> String {
    match canopy {
        Some(c) => format!(", {} forest tiles past {:.0} m", c.tiles.len(), c.band[0]),
        None => String::new(),
    }
}

/// A kind's canopy (#1936): none without a `tile`; from its trees on a
/// ground, from the forest its recipe grows on a far ring.
fn kind_canopy(
    kind: &KindGroup,
    atlas: &crate::render::impostor::bake::Atlas,
    made: &MadeTerrain,
    models: &crate::scatter::ModelAssets,
    far: Option<&FarCanopy>,
) -> Option<crate::render::impostor::KindCanopy> {
    use crate::render::impostor::{canopy, KindCanopy, FAR_TILE, TILE};
    if kind.tile <= 0.0 {
        return None;
    }
    let crown = canopy::crown_height(&atlas.images);
    // The crowns' pattern is the model's own, the same on every terrain
    let seed = (crate::scatter::rank_of(&kind.asset) * 65_536.0).floor();
    let band = crate::scatter::band_of(kind.tile);
    let look = canopy::look_of(&atlas.images, kind.spacing, seed, kind.thin, band[1]);
    let tiles = match far {
        None => canopy::of_trees(&kind.trees, TILE, crown),
        Some(fc) => {
            let recipe = made.recipe.as_ref()?;
            let spec = &recipe.source.spec;
            // A rule grows this kind by its model's share of its weights
            let pick = |rule: &crate::spec::ScatterRule| -> f32 {
                let Some(imp) = rule.impostor else {
                    return 0.0;
                };
                if imp.tile.max(0.0) != kind.tile || imp.thin != kind.thin {
                    return 0.0;
                }
                let choices = rule.choices();
                let total: f32 = choices.iter().map(|c| c.1).sum();
                let mine: f32 = choices
                    .iter()
                    .filter(|c| models.get(c.0) == kind.asset)
                    .map(|c| c.1)
                    .sum();
                if total > 0.0 {
                    mine / total
                } else {
                    0.0
                }
            };
            let typical = spec
                .scatter
                .iter()
                .find(|r| pick(r) > 0.0)
                .map_or(1.0, |r| 0.5 * (r.scale[0] + r.scale[1]));
            let forest = crate::scatter::FarForest::new(
                spec,
                &recipe.maps,
                &made.config,
                recipe.seed,
                fc.ground?,
                pick,
            );
            if forest.is_empty() {
                return None;
            }
            let pos = fc.pos;
            let keys = canopy::keys_over(
                [pos[0], pos[2]],
                [pos[0] + made.config.width, pos[2] + made.config.depth],
                FAR_TILE,
            );
            let step = FAR_TILE / canopy::CELLS as f32;
            // A point is read once though four tiles' rings reach it
            let mut memo: std::collections::HashMap<(i64, i64), canopy::Point> =
                std::collections::HashMap::new();
            canopy::build(keys, FAR_TILE, |ix, iz| {
                *memo.entry((ix, iz)).or_insert_with(|| {
                    let g = forest.at(ix as f32 * step - pos[0], iz as f32 * step - pos[2])?;
                    let base = pos[1] + g.ground;
                    if g.trees > 0.0 {
                        Some((
                            base + (crown * g.scales - g.sunk) / g.trees,
                            g.squares,
                            g.trees,
                        ))
                    } else {
                        Some((base + crown * typical, 0.0, 0.0))
                    }
                })
            })
        }
    };
    (!tiles.is_empty()).then_some(KindCanopy { band, tiles, look })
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
///
/// A far ring (`far = true`, #1890) is built after the rest, around them
/// ([`build_far`]), and isn't in what this returns: it is drawn, and is
/// no one's ground.
pub fn bind_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    bound: &mut BoundScene,
    focus: Option<[f32; 3]>,
) -> Vec<LoadedTerrain> {
    bind_terrains(renderer, device, queue, world, bound, focus).0
}

/// [`bind_terrain`], with every streamed tile's stand-in as ground (#2287,
/// [`crate::stand_in::ground`]), in or out: what the scene binder hands the
/// host with the tiles' ground, so a point on a tile that is out reads the
/// shape drawn there.
pub fn bind_terrains(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    bound: &mut BoundScene,
    focus: Option<[f32; 3]>,
) -> (Vec<LoadedTerrain>, Vec<GroundTile>) {
    let (loaded, stand_ins, _) =
        bind_terrains_holding(renderer, device, queue, world, bound, focus, false);
    (loaded, stand_ins)
}

/// [`bind_terrains`], with `hold` leaving each streamed terrain's trees
/// unspawned when there is a `focus` (#2382, [`HeldTrees`]): what the
/// player's binder hands its streamer, which spawns those near the camera.
/// Their cards are drawn from the bind as before.
pub(crate) fn bind_terrains_holding(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    _bound: &mut BoundScene,
    focus: Option<[f32; 3]>,
    hold: bool,
) -> (Vec<LoadedTerrain>, Vec<GroundTile>, Vec<HeldTrees>) {
    flint_core::scope!("load_terrain");
    let scope = renderer.asset_scope();
    let mut loaded = Vec::new();
    let mut rings = Vec::new();
    let mut stand_ins = Vec::new();
    let mut held = Vec::new();
    for (entity, name, made, far) in scene_terrains(world, &scope.project, &scope.scene_dir, focus)
    {
        if let Some(far) = far {
            rings.push((entity, name, made, far));
            continue;
        }
        // What grows on it (#1825): spawned before the host loads the
        // scene's models, so they draw, and before physics builds, so they
        // stand; and past a distance, drawn as cards (#1892). A streamed
        // one's are held for the streamer, which spawns those near the
        // camera (#2382)
        let hold = hold && focus.is_some() && streams(world, entity);
        let (report, models) = scatter_or_hold(
            world,
            entity,
            &name,
            &made,
            &scope.project,
            &scope.scene_dir,
            hold,
        )
        .map_or((None, None), |(report, models)| (Some(report), models));
        // Its rock (#1988): pieces that stand, a mesh a rule drawn
        rocks(world, entity, &name, &made, Some((renderer, device, queue)));
        let unbaked = impostors_unbaked(
            renderer,
            device,
            queue,
            world,
            entity,
            &name,
            &made,
            report.as_ref().map(|r| &r.scattered),
            &scope,
            None,
        );
        if let (Some(report), Some(models)) = (report, models) {
            held.extend(HeldTrees::of(
                world, entity, &name, &made, report, models, &unbaked,
            ));
        }
        // A tile that streams keeps its stand-in for when it goes (#1893),
        // drawn and as ground (#2287)
        if streams(world, entity) {
            put_stand_in(renderer, device, queue, world, entity, &made);
            stand_ins.push(stand_in_ground(
                world,
                entity,
                &name,
                &made,
                &scope.project,
                &scope.scene_dir,
            ));
        }
        loaded.push(build_terrain(
            renderer, device, queue, world, entity, &name, made,
        ));
    }
    // The tiles left to stream in (#1893): their stand-ins and their far
    // trees from now, so the range is whole wherever the camera is, and the
    // ground they would be for the far rings to stand round
    let (outside, theirs) = streamed_out(
        renderer,
        device,
        queue,
        world,
        &scope,
        focus,
        !rings.is_empty(),
    );
    stand_ins.extend(theirs);
    // The far rings, around the ground just built and the tiles to come
    // (#1890), its rim kept for a ring rebuilt in play (#1945)
    if rings.is_empty() {
        return (loaded, stand_ins, held);
    }
    let ground = SceneGround::new(loaded.iter().map(LoadedTerrain::ground).chain(outside));
    let rim = ground.as_ref().and_then(Rim::of);
    for (entity, name, made, far) in rings {
        build_far(
            renderer,
            device,
            queue,
            world,
            entity,
            &name,
            made,
            far,
            rim.as_ref(),
        );
    }
    if let Some(feature) = renderer.feature_mut::<TerrainFeature>() {
        feature.keep_rim(rim);
    }
    (loaded, stand_ins, held)
}

/// Whether `entity`'s terrain streams (#1889: its `load_radius`) and is
/// ground, not a far ring.
fn streams(world: &FlintWorld, entity: EntityId) -> bool {
    crate::stream::streams(&world.view(entity, crate::components::TERRAIN))
}

/// `entity`'s stand-in (#1893, [`crate::stand_in`]) made of `made` and put
/// into `renderer`: drawn while its tile isn't in.
fn put_stand_in(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    entity: EntityId,
    made: &MadeTerrain,
) {
    let scope = renderer.asset_scope();
    let pos = position_of(world, entity, made);
    let config = &made.config;
    let chunk = crate::stand_in::stand_in(
        &made.heightmap,
        config,
        made.tile.as_ref().map(|t| &t.range),
    );
    let transform = Transform {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        ..Default::default()
    };
    if let Some(feature) = renderer.feature_mut::<TerrainFeature>() {
        feature.put_stand_in(
            device,
            queue,
            &scope,
            entity,
            &chunk,
            &transform,
            config.texture_tile,
            config.metallic,
            config.roughness,
            splat_arg(&made.splat),
            &config.layer_textures,
            &config.layer_surfaces,
            &scope.scene_dir,
        );
    }
}

/// The streamed tiles the bind left out (#1893: past their load radius of
/// `focus`), each made from its recipe: its stand-in put, and its far
/// trees' cards handed over (its range's placements made once, each tile
/// taking its share). With `rims`, each one's ground as a far ring stands
/// round it ([`grid_of`](crate::stand_in::grid_of): its drawn heights, no
/// chunk made), which is returned first; nothing of it is a collider.
/// Returned second: each one's stand-in as ground (#2287), what a point on
/// it reads until it is in.
#[allow(clippy::too_many_arguments)]
fn streamed_out(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    scope: &flint_core::project::AssetScope,
    focus: Option<[f32; 3]>,
    rims: bool,
) -> (Vec<GroundTile>, Vec<GroundTile>) {
    // With no focus every tile was made
    let left = left_to_stream(world, &scope.project, &scope.scene_dir, focus);
    if left.is_empty() {
        return (Vec::new(), Vec::new());
    }
    flint_core::scope!("terrain::stand_ins");
    let start = web_time::Instant::now();
    // A range's placements, by its recipe and size: every tile's share
    type RangeKey = (PathBuf, [u32; 3]);
    let mut ranges: Vec<(RangeKey, Option<crate::scatter::Scattered>)> = Vec::new();
    let mut out = Vec::new();
    let mut stand_ins = Vec::new();
    for (entity, name) in &left {
        let made = {
            let view = world.view(*entity, crate::components::TERRAIN);
            match make_terrain(&view, &scope.project, &scope.scene_dir) {
                Ok(made) => made,
                // Said again when it streams in
                Err(e) => {
                    tracing::warn!("Terrain entity '{name}': {e}");
                    continue;
                }
            }
        };
        put_stand_in(renderer, device, queue, world, *entity, &made);
        // Its rock drawn from now, as its stand-in is (#2279): its meshes,
        // which stay while it comes and goes; its pieces, which collide,
        // come in with it
        rock_parts(
            world,
            *entity,
            name,
            &made,
            Some((renderer, device, queue)),
            false,
        );
        stand_ins.push(stand_in_ground(
            world,
            *entity,
            name,
            &made,
            &scope.project,
            &scope.scene_dir,
        ));
        let key = made.recipe.as_ref().map(|r| {
            let c = &made.config;
            (
                r.source.path.clone(),
                [
                    c.width.to_bits(),
                    c.depth.to_bits(),
                    c.height_scale.to_bits(),
                ],
            )
        });
        let share = key.and_then(|key| {
            let at = match ranges.iter().position(|(k, _)| *k == key) {
                Some(at) => at,
                None => {
                    ranges.push((key, crate::scatter::range_placed(&made)));
                    ranges.len() - 1
                }
            };
            ranges[at]
                .1
                .as_ref()
                .map(|all| crate::scatter::share_of(all, &made))
        });
        impostors(
            renderer,
            device,
            queue,
            world,
            *entity,
            name,
            &made,
            share.as_ref(),
            scope,
            None,
        );
        if rims {
            let origin = position_of(world, *entity, &made);
            out.push(GroundTile {
                entity: *entity,
                name: name.clone(),
                grid: crate::stand_in::grid_of(&made.heightmap, &made.config),
                origin,
                size: [made.config.width, made.config.depth],
                height_scale: made.config.height_scale,
                chunks: 0,
                splat: None,
                range: made.tile.map(|t| t.range),
                heightmap: made.heightmap,
            });
        }
    }
    tracing::info!(
        "{} terrain tiles left to stream in drawn as stand-ins, made in {:.0} ms",
        left.len(),
        start.elapsed().as_secs_f64() * 1000.0
    );
    (out, stand_ins)
}

/// Build a far ring (#1890, [`crate::far`]) made of `made` into `renderer`
/// for `entity`, around the playable ground's `rim` (the bind's, which the
/// feature keeps: the player's recipe watch rebuilds a ring round it again,
/// #1945): one mesh, one draw (in place of the one `entity` drew), a hole
/// where the ground is and a stitch to its border, casting no shadow. It
/// has no collider; its recipe's `[[scatter]]` is placed off the playable
/// ground out to the ring's reach and drawn as cards alone (#1944,
/// [`far_trees`]). Returns the mesh's numbers, `None` when the renderer has
/// no terrain feature or the ring is a tile (a ring is a recipe of its own).
#[allow(clippy::too_many_arguments)]
pub fn build_far(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    made: MadeTerrain,
    far: FarRing,
    rim: Option<&Rim>,
) -> Option<FarMesh> {
    let scope = renderer.asset_scope();
    let at = world
        .view(entity, comp::TRANSFORM)
        .vec3("position", [0.0; 3]);
    let ring = far_made(name, made, far, rim, at, &scope)?;
    put_far(renderer, device, queue, world, entity, name, ring)
}

/// A far ring made, ready to upload (#2154): everything [`build_far`]
/// does before the GPU, its forest's cards with it, which the recipe
/// watch makes on its thread.
pub struct FarMade {
    made: MadeTerrain,
    pos: [f32; 3],
    mesh: FarMesh,
    cards: Option<ImpostorsMade>,
    /// It has no playable ground to stand round, so it is drawn whole.
    whole: bool,
}

/// [`build_far`]'s work with no GPU and no world: the ring `name` made of
/// `made` round `rim`, its entity's transform at `at`; its mesh, and its
/// forest placed on it and made into cards. `None` (warned) for a tile.
pub fn far_made(
    name: &str,
    made: MadeTerrain,
    far: FarRing,
    rim: Option<&Rim>,
    at: [f32; 3],
    scope: &flint_core::project::AssetScope,
) -> Option<FarMade> {
    if made.tile.is_some() {
        tracing::warn!(
            "terrain '{name}': a far ring can't be a tile of a range, so it isn't drawn"
        );
        return None;
    }
    let pos = made.position(at);
    let mesh = far_mesh_around(&made.heightmap, &made.config, pos, rim, far);
    // Its forest, on the heights just made (#1944): cards near the ground,
    // forest tiles past them (#1936)
    let ground = far_ground(&made, &mesh, pos, far, rim);
    let trees = ground.as_ref().and_then(|g| far_trees(name, &made, g));
    let canopy = FarCanopy {
        ground: ground.as_ref(),
        pos,
    };
    let cards = impostors_made(name, &made, trees.as_ref(), at, scope, Some(&canopy));
    Some(FarMade {
        made,
        pos,
        mesh,
        cards,
        whole: rim.is_none(),
    })
}

/// [`build_far`]'s upload: the ring made in `ring` (its mesh and its
/// forest's cards) put in place of the one `entity` drew. Returns the
/// mesh's numbers, `None` when the renderer has no terrain feature.
pub fn put_far(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &mut FlintWorld,
    entity: EntityId,
    name: &str,
    ring: FarMade,
) -> Option<FarMesh> {
    let FarMade {
        made,
        pos,
        mesh,
        cards,
        whole,
    } = ring;
    let scope = renderer.asset_scope();
    put_impostors(renderer, device, queue, world, entity, cards);
    let scene_dir = scope.scene_dir.as_path();
    let MadeTerrain {
        config,
        heightmap,
        splat,
        recipe,
        ..
    } = made;
    if whole {
        tracing::warn!(
            "terrain '{name}': a far ring with no playable terrain in the scene to stand around; drawn whole"
        );
    }
    let transform = Transform {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        ..Default::default()
    };
    let splat_arg = splat_arg(&splat);
    let Some(feature) = renderer.feature_mut::<TerrainFeature>() else {
        tracing::warn!("terrain '{name}': this renderer has no terrain feature, so it isn't drawn");
        return None;
    };
    // Its steps are fixed in the mesh: one item, at every distance
    feature.set_lod_distance(0.0);
    feature.set_far(true);
    feature.put(
        device,
        queue,
        &scope,
        entity,
        std::slice::from_ref(&mesh.chunk),
        0,
        &transform,
        config.texture_tile,
        config.metallic,
        config.roughness,
        splat_arg,
        &config.layer_textures,
        &config.layer_surfaces,
        scene_dir,
    );
    let from = recipe
        .as_ref()
        .map(|r| format!(" from {}", r.words()))
        .unwrap_or_default();
    tracing::info!(
        "Loaded far ring '{name}'{from}: {}x{} heightmap over {}x{} world units, one draw of {} triangles ({:.0}% of the full grid's; chunks by step 1/2/4/8: {:?}), {} of them stitched to the ground",
        heightmap.width,
        heightmap.depth,
        config.width,
        config.depth,
        mesh.triangles,
        100.0 * mesh.triangles as f64 / mesh.full_triangles.max(1) as f64,
        mesh.chunks_at,
        mesh.stitched,
    );
    Some(mesh)
}

/// The ground a far ring's forest stands round (#1944, #1945): its
/// `rim`'s footprint in the ring's frame (its corner at world `pos`), the
/// heights its `mesh` draws, and its reach. `None` with no recipe, no rule
/// or no ground to stand round (a ring drawn whole has nowhere its forest
/// would run on from).
fn far_ground<'a>(
    made: &MadeTerrain,
    mesh: &'a FarMesh,
    pos: [f32; 3],
    far: FarRing,
    rim: Option<&Rim>,
) -> Option<crate::scatter::FarGround<'a>> {
    let recipe = made.recipe.as_ref()?;
    if recipe.source.spec.scatter.is_empty() {
        return None;
    }
    let world = rim?.footprint();
    Some(crate::scatter::FarGround {
        surface: &mesh.surface,
        footprint: crate::far::Footprint {
            min: [world.min[0] - pos[0], world.min[1] - pos[2]],
            max: [world.max[0] - pos[0], world.max[1] - pos[2]],
        },
        reach: far.reach,
    })
}

/// What a far ring's `[[scatter]]` places on its `ground` (#1944,
/// [`crate::scatter::far_placed`]): off the playable ground and within the
/// ring's reach of it (a rule with forest tiles, to its cards' cut, #1936).
/// `None` with no reach.
fn far_trees(
    name: &str,
    made: &MadeTerrain,
    ground: &crate::scatter::FarGround,
) -> Option<crate::scatter::Scattered> {
    let recipe = made.recipe.as_ref()?;
    if ground.reach <= 0.0 {
        return None;
    }
    let start = web_time::Instant::now();
    let placed = crate::scatter::far_placed(
        &recipe.source.spec,
        &recipe.maps,
        &made.config,
        recipe.seed,
        ground,
    );
    for capped in placed.capped.iter().filter(|c| c.by_limit) {
        tracing::warn!(
            "Far ring '{name}': scatter rule '{}' stopped at {} placements: a far ring places at most {} cards",
            capped.rule,
            capped.kept,
            crate::scatter::IMPOSTOR_LIMIT,
        );
    }
    tracing::info!(
        "Far ring '{name}': {} trees placed within {:.0} m of the playable ground in {:.0} ms",
        placed.placements.len(),
        ground.reach,
        start.elapsed().as_secs_f64() * 1000.0
    );
    Some(placed)
}

// The splat map as the feature takes it: none, a file, or pixels.
pub(crate) fn splat_arg(splat: &SplatMap) -> TerrainSplat<'_> {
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
    let terrain = terrain_of(&made);
    build_made_terrain(renderer, device, queue, world, entity, name, made, terrain)
}

/// The chunks [`build_terrain`] makes of `made`: no GPU, so the recipe
/// watch makes them on its thread (#2154).
pub fn terrain_of(made: &MadeTerrain) -> Terrain {
    let range = made.tile.as_ref().map(|t| t.range.clone());
    Terrain::generate_tile(&made.heightmap, &made.config, range)
}

/// [`build_terrain`] with its chunks made already ([`terrain_of`]).
#[allow(clippy::too_many_arguments)]
pub fn build_made_terrain(
    renderer: &mut SceneRenderer,
    device: &wgpu::Device,
    queue: &wgpu::Queue,
    world: &FlintWorld,
    entity: EntityId,
    name: &str,
    made: MadeTerrain,
    terrain: Terrain,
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
        ..
    } = made;
    let beside = terrain.range.as_ref().map_or(0, |r| r.neighbours());

    let transform = Transform {
        position: Vec3::new(pos[0], pos[1], pos[2]),
        ..Default::default()
    };

    let splat_arg = splat_arg(&splat);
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
