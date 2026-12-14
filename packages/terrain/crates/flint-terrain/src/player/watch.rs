//! A terrain made from its recipe, rebaked when the recipe is saved (#1697).
//!
//! The subsystem keeps a [`SpecWatch`] for each recipe the scene's terrains
//! name: one for a terrain of its own, one for a range's every tile (#1888),
//! which a save rebuilds together. A range that streams (#1889) is watched
//! whole, every tile in or out (#1950): when the bake is done, the tiles in
//! then are built again, those on their way in start over from the new
//! recipe ([`Streamer::start_over`]), and those out read it when they next
//! stream in, since their work bakes it again. At `Stage::PreScripts` it asks
//! `flint_core::file_watch` about the spec every [`POLL_FRAMES`] frames (the
//! player's watcher thread answers, so a look never waits on the disk,
//! #633), and on a change reads and bakes it on a thread of its own: the
//! cache answers at once when nothing the bake reads changed (a texture,
//! the grass), and a real bake doesn't stall the frames. When the thread is
//! done each terrain is built again from its component over the new recipe
//! ([`made_from`], [`build_terrain`]): chunks, material, its tile of the
//! scene's ground in the run's resources (its grass the grass package's,
//! which grows again on the new ground, #1742), the `terrain` module's
//! heights, and the kernel's `Surfaces` put in again, which the physics
//! package takes at `Stage::Scripts` the same frame and makes the
//! heightfields of. A spec that no longer reads keeps the terrains as they
//! were, with a warning.
//!
//! A far ring's recipe is watched too (#1945): a ring is nobody's ground,
//! so it is kept apart from the terrains (found by its component,
//! `far = true`, as every terrain is found in the world). A save rebakes it on the same
//! thread and builds it again through [`build_far`], round the rim the
//! bind kept in the terrain feature ([`Rim`](crate::far::Rim): the whole
//! range's border, tiles in or not), in place of the one drawn; the ground,
//! the heights and physics' surfaces don't move.
//!
//! **The frame only uploads** (#2154): the thread is handed each terrain's
//! and ring's component as it was when the save was heard (cloned, as a
//! streamed tile's work is, [`crate::stream::TileOrder`]), the ring's rim
//! and the renderer's asset scope, and after the bake makes every terrain
//! ([`made_from`]) and the meshes: a terrain's chunks ([`terrain_of`]), a
//! ring's mesh with its forest placed and made into cards ([`far_made`]).
//! When it is done the frame puts them in ([`build_made_terrain`],
//! [`put_far`]). A streamed tile out when the save was heard and in when
//! the bake is done is made on the frame, as every terrain was before.

use crate::components as comp;
use crate::far::{FarRing, Rim};
use crate::player::{Streamer, TerrainGround};
use crate::render::TerrainFeature;
#[cfg(doc)]
use crate::scene::{build_far, build_terrain};
use crate::scene::{build_made_terrain, far_made, put_far, terrain_of, FarMade};
use crate::source::{self, made_from, MadeTerrain, Recipe, SpecSource};
use crate::Terrain;
use flint_core::file_watch::{self, Stamp};
use flint_core::project::{AssetScope, Project};
use flint_core::EntityId;
use flint_package::bind::SceneGround;
use flint_package::surfaces::{SurfaceGrid, Surfaces};
use flint_package::{SceneCtx, StageCtx};
use std::path::{Path, PathBuf};
use std::thread::JoinHandle;

/// Frames between two looks at the spec: a quarter second at 60 Hz.
pub const POLL_FRAMES: u32 = 15;

/// A recipe the scene's terrains are made from, and a bake under way.
pub struct SpecWatch {
    /// The terrains made from it, entity and name: one, or a range's tiles,
    /// streamed or not.
    terrains: Vec<(EntityId, String)>,
    /// The far rings made from it (#1945), entity and name.
    rings: Vec<(EntityId, String)>,
    path: PathBuf,
    stamp: Option<Stamp>,
    frames: u32,
    job: Option<JoinHandle<Result<Remade, String>>>,
}

/// A terrain or far ring the watch's thread makes again (#2154): its
/// component as it was when the save was heard.
struct Order {
    entity: EntityId,
    name: String,
    component: toml::Value,
    /// Its entity's transform's position.
    at: [f32; 3],
}

/// What the watch's thread is handed besides the recipe's path (#2154).
struct Handed {
    /// The terrains in when the save was heard (each that doesn't stream,
    /// each streamed tile in).
    terrains: Vec<Order>,
    rings: Vec<(Order, FarRing)>,
    /// The rim the bind kept, which a ring is built round.
    rim: Option<Rim>,
    project: Project,
    scene_dir: PathBuf,
    /// The renderer's: where a ring's tree models are found.
    scope: AssetScope,
    /// Whether to make meshes: a host lending no renderer or GPU builds
    /// none, and only reads the recipe.
    meshes: bool,
}

/// The thread's work, done: the recipe, and every terrain and ring made of
/// it or why one couldn't be (then each stays as it was).
struct Remade {
    recipe: Recipe,
    made: Result<Made, String>,
}

/// The terrains and rings made of a new recipe, with their meshes.
#[derive(Default)]
struct Made {
    /// Each terrain handed, made, with its chunks (`None`: no meshes).
    terrains: Vec<(EntityId, MadeTerrain, Option<Terrain>)>,
    /// Each ring, entity and name, made with its mesh and cards (`None`:
    /// no meshes, or a ring that can't be drawn, which was warned).
    rings: Vec<(EntityId, String, Option<FarMade>)>,
}

impl Handed {
    /// The recipe at `path` baked, then everything made of it.
    fn remake(self, path: &Path, seed: Option<u64>, disk: Option<&Path>) -> Result<Remade, String> {
        let recipe = Recipe::bake(path, seed, disk)?;
        let made = self.make(&recipe);
        Ok(Remade { recipe, made })
    }

    /// Every terrain and ring made of `recipe` first (so a recipe that no
    /// longer cuts leaves them all as they were), then their meshes.
    fn make(self, recipe: &Recipe) -> Result<Made, String> {
        let reports = flint_ecs::ReadReports::new();
        let made_of = |order: &Order| {
            let view = flint_ecs::ComponentView::of(
                &order.name,
                comp::TERRAIN,
                Some(&order.component),
                &reports,
            );
            made_from(&view, Some(recipe.clone()), &self.project, &self.scene_dir)
        };
        let terrains = self
            .terrains
            .iter()
            .map(made_of)
            .collect::<Result<Vec<_>, _>>()?;
        let rings = self
            .rings
            .iter()
            .map(|(order, _)| made_of(order))
            .collect::<Result<Vec<_>, _>>()?;
        let mut made = Made::default();
        for (order, terrain) in self.terrains.iter().zip(terrains) {
            let chunks = self.meshes.then(|| terrain_of(&terrain));
            made.terrains.push((order.entity, terrain, chunks));
        }
        for ((order, far), ring) in self.rings.iter().zip(rings) {
            let ring = self.meshes.then(|| {
                far_made(
                    &order.name,
                    ring,
                    *far,
                    self.rim.as_ref(),
                    order.at,
                    &self.scope,
                )
            });
            made.rings
                .push((order.entity, order.name.clone(), ring.flatten()));
        }
        Ok(made)
    }
}

impl SpecWatch {
    /// A watch for each recipe the scene's terrains and far rings are made
    /// from, when the player watches files (not under `--no-hot-reload`):
    /// every terrain naming it, not only those the bind built (#1950: a
    /// streamed tile out at the bind comes in later), and every far ring
    /// (#1945), kept apart since it stands on no ground.
    pub fn all(ctx: &SceneCtx) -> Vec<Self> {
        if file_watch::mode() == file_watch::Mode::Off {
            return Vec::new();
        }
        let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
        Self::of(ctx.world, ctx.project, scene_dir)
    }

    /// The watches of `world`'s terrains and far rings, one a recipe,
    /// whether or not anything is watching files.
    fn of(
        world: &flint_ecs::FlintWorld,
        project: &flint_core::project::Project,
        scene_dir: &Path,
    ) -> Vec<Self> {
        let mut watches: Vec<Self> = Vec::new();
        for entity in world.all_entities() {
            let view = world.view(entity.id, comp::TERRAIN);
            if !view.exists() {
                continue;
            }
            let far = FarRing::of(&view).is_some();
            let Some(Ok(path)) = source::spec_path(&view, project, scene_dir) else {
                continue;
            };
            let at = match watches.iter().position(|w| w.path == path) {
                Some(at) => at,
                None => {
                    watches.push(Self {
                        terrains: Vec::new(),
                        rings: Vec::new(),
                        stamp: file_watch::stamp(&path),
                        path,
                        frames: 0,
                        job: None,
                    });
                    watches.len() - 1
                }
            };
            let watch = &mut watches[at];
            if far {
                watch.rings.push((entity.id, entity.name));
            } else {
                watch.terrains.push((entity.id, entity.name));
            }
        }
        watches
    }

    /// The terrains made from it, far rings last.
    pub fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.terrains.iter().chain(&self.rings).map(|(id, _)| *id)
    }

    /// One frame's look: a finished bake built in (handing back the recipe
    /// it was built from, so the live reread takes it as its base), else
    /// (every [`POLL_FRAMES`]) a changed spec sent to be baked. `streamer`
    /// is the scene's streamed tiles, which say which of its terrains are
    /// in now.
    pub fn poll(
        &mut self,
        ctx: &mut StageCtx,
        streamer: Option<&mut Streamer>,
    ) -> Option<SpecSource> {
        if self.job.as_ref().is_some_and(|job| job.is_finished()) {
            let job = self.job.take().expect("checked above");
            let result = job
                .join()
                .unwrap_or_else(|_| Err("the bake panicked".to_string()));
            return self.build(result, ctx, streamer);
        }
        self.frames = self.frames.wrapping_add(1);
        if self.job.is_some() || self.frames % POLL_FRAMES != 0 {
            return None;
        }
        let now = file_watch::stamp(&self.path);
        if now == self.stamp || now.is_none() {
            return None;
        }
        self.stamp = now;
        // A range's tiles bake at one seed: the first one's
        let first = self.entities().next()?;
        let seed = ctx
            .world
            .view(first, comp::TERRAIN)
            .opt_i64("seed")
            .map(|s| s as u64);
        let disk = source::cache_dir(ctx.project, scene_dir(ctx.scene_path));
        let path = self.path.clone();
        tracing::info!(
            target: "player",
            "[terrain] {} saved: baking it again",
            flint_core::project::shown(&path)
        );
        let handed = self.handed(ctx, streamer.as_deref());
        self.job = Some(std::thread::spawn(move || {
            handed.remake(&path, seed, disk.as_deref())
        }));
        None
    }

    /// What the thread makes again (#2154): every ring, and the terrains in
    /// now, each component as it is now.
    fn handed(&self, ctx: &StageCtx, streamer: Option<&Streamer>) -> Handed {
        let order = |(entity, name): &(EntityId, String)| Order {
            entity: *entity,
            name: name.clone(),
            component: ctx
                .world
                .get_component(*entity, comp::TERRAIN)
                .cloned()
                .unwrap_or_else(|| toml::Value::Table(Default::default())),
            at: ctx
                .world
                .view(*entity, flint_core::components::TRANSFORM)
                .vec3("position", [0.0; 3]),
        };
        let terrains = self
            .terrains
            .iter()
            .filter(|(entity, _)| streamer.and_then(|s| s.is_in(*entity)).unwrap_or(true))
            .map(order)
            .collect();
        let rings = self
            .rings
            .iter()
            .filter_map(|ring| {
                let far = FarRing::of(&ctx.world.view(ring.0, comp::TERRAIN))?;
                Some((order(ring), far))
            })
            .collect();
        let scene_dir = scene_dir(ctx.scene_path).to_path_buf();
        let renderer = ctx.renderer.as_deref();
        Handed {
            terrains,
            rings,
            rim: renderer
                .and_then(|r| r.feature::<TerrainFeature>())
                .and_then(|f| f.rim().cloned()),
            scope: renderer.map_or_else(
                || AssetScope::new(ctx.project.clone(), scene_dir.clone()),
                |r| AssetScope::clone(&r.asset_scope()),
            ),
            project: ctx.project.clone(),
            scene_dir,
            meshes: renderer.is_some() && ctx.gpu.is_some(),
        }
    }

    /// The terrains built again from the new recipe (which it hands back),
    /// or left as they were: each that doesn't stream, and each streamed
    /// tile that is in now (#1950). A streamed tile on its way in starts
    /// over from the new recipe, and one out reads it when it comes in.
    /// What the thread made is uploaded (#2154); a tile in now that wasn't
    /// when the save was heard is made here.
    fn build(
        &self,
        result: Result<Remade, String>,
        ctx: &mut StageCtx,
        mut streamer: Option<&mut Streamer>,
    ) -> Option<SpecSource> {
        let shown = flint_core::project::shown(&self.path);
        let Remade { recipe, made } = match result {
            Ok(remade) => remade,
            Err(e) => {
                tracing::warn!("[terrain] {shown}: {e}; the terrain stays as it was");
                return None;
            }
        };
        let source = recipe.source.clone();
        for issue in &recipe.source.issues {
            tracing::warn!("[terrain] {shown}: {issue}");
        }
        let words = recipe.words();
        let scene_dir = scene_dir(ctx.scene_path);
        let Made {
            terrains: mut made_terrains,
            rings,
        } = match made {
            Ok(made) => made,
            Err(e) => {
                tracing::warn!("[terrain] {shown}: {e}; the terrain stays as it was");
                return None;
            }
        };
        // Built again now: each terrain that doesn't stream, and each
        // streamed tile that is in
        let now: Vec<&(EntityId, String)> = self
            .terrains
            .iter()
            .filter(|(entity, _)| {
                let is_in = streamer.as_deref().and_then(|s| s.is_in(*entity));
                is_in.unwrap_or(true)
            })
            .collect();
        // Each made: the thread's, else (a tile that came in during the
        // bake) here, every one before any is built, so a recipe that no
        // longer cuts leaves them all as they were
        let mut made = Vec::with_capacity(now.len());
        for (entity, _) in now.iter().copied() {
            match made_terrains.iter().position(|(e, ..)| e == entity) {
                Some(at) => {
                    let (_, terrain, chunks) = made_terrains.swap_remove(at);
                    made.push((terrain, chunks));
                }
                None => {
                    let view = ctx.world.view(*entity, comp::TERRAIN);
                    match made_from(&view, Some(recipe.clone()), ctx.project, scene_dir) {
                        Ok(terrain) => made.push((terrain, None)),
                        Err(e) => {
                            tracing::warn!("[terrain] {shown}: {e}; the terrain stays as it was");
                            return None;
                        }
                    }
                }
            }
        }
        // A tile that went out during the bake: its made terrain is let go
        // of with the rest of what the thread handed back
        drop(made_terrains);
        if ctx.renderer.is_none() || ctx.gpu.is_none() {
            return None;
        }
        // A tile's work under way read the recipe before the save: it
        // starts over (before the ground is read, since one arriving is
        // taken off it)
        let entities: Vec<EntityId> = self.terrains.iter().map(|(id, _)| *id).collect();
        let moved = streamer
            .as_deref_mut()
            .is_some_and(|s| s.start_over(&entities, ctx));
        if now.len() < self.terrains.len() {
            tracing::info!(
                target: "player",
                "[terrain] {shown}: {} of its {} tiles are in and built again; the rest read it as they stream in",
                now.len(),
                self.terrains.len()
            );
        }
        let (Some(renderer), Some((device, queue))) = (ctx.renderer.as_deref_mut(), ctx.gpu) else {
            return None;
        };
        // The far rings (#1945), made round the rim the bind kept: drawn,
        // and nobody's ground, so nothing else moves for them
        for (entity, name, ring) in rings {
            let Some(ring) = ring else {
                continue;
            };
            if put_far(renderer, device, queue, ctx.world, entity, &name, ring).is_some() {
                tracing::info!(target: "player", "[terrain] far ring '{name}' rebuilt from {words}");
            }
        }
        // No terrain in to build: the ground moves only if a tile arriving
        // was taken off it
        if now.is_empty() {
            if moved {
                let ground = ctx.resources.get::<SceneGround>();
                ctx.script.set_module_state(TerrainGround::of(ground));
            }
            return Some(source);
        }
        let mut gone = Vec::new();
        let mut grids = Vec::new();
        let mut ground = ctx
            .resources
            .get::<SceneGround>()
            .cloned()
            .unwrap_or(SceneGround {
                tiles: Vec::new(),
                stand_ins: Vec::new(),
            });
        for ((entity, name), (made, chunks)) in now.into_iter().zip(made) {
            // What grows on it, again (#1825): the old placements despawned
            // (their bodies with them, below), the new ones spawned, whose
            // models the player loads this frame as any spawn's and whose
            // bodies physics makes at its next sync
            for id in crate::scatter::scattered_children(ctx.world, *entity, name) {
                gone.extend(ctx.world.despawn(id).unwrap_or_default());
            }
            let report =
                crate::scene::scatter(ctx.world, *entity, name, &made, ctx.project, scene_dir);
            // Its rock again (#1988), its meshes uploaded over the old
            crate::scene::rocks(
                ctx.world,
                *entity,
                name,
                &made,
                Some((&mut *renderer, device, queue)),
            );
            // Its far trees' cards again (#1892), from the renderer's scope;
            // another terrain's stay
            let scope = renderer.asset_scope();
            crate::scene::impostors(
                renderer,
                device,
                queue,
                ctx.world,
                *entity,
                name,
                &made,
                report.as_ref().map(|r| &r.scattered),
                &scope,
                None,
            );
            let spec = made.recipe.as_ref().map(|r| r.source.spec.clone());
            let chunks = chunks.unwrap_or_else(|| terrain_of(&made));
            let loaded = build_made_terrain(
                renderer, device, queue, ctx.world, *entity, name, made, chunks,
            );
            let tile = loaded.ground();
            grids.push(SurfaceGrid::of_ground(&tile));
            ground.put(tile);
            // A streamed tile's trees are the ones it despawns when it goes
            if let Some(streamer) = streamer.as_deref_mut() {
                streamer.rebuilt(*entity, ctx.world, spec.as_ref());
            }
            tracing::info!(target: "player", "[terrain] '{name}' rebuilt from {words}");
        }
        ctx.script
            .set_module_state(TerrainGround::of(Some(&ground)));
        // Beside what a streamed tile put there this frame (#1889)
        let surfaces = ctx.resources.get_or_insert_with(Surfaces::default);
        surfaces
            .grids
            .retain(|g| grids.iter().all(|n| n.entity != g.entity));
        surfaces.grids.extend(grids);
        surfaces.gone.extend(gone);
        ctx.resources.insert(ground);
        Some(source)
    }
}

fn scene_dir(scene_path: &str) -> &Path {
    Path::new(scene_path).parent().unwrap_or(Path::new(""))
}

#[cfg(test)]
mod tests {
    use super::*;
    use flint_ecs::FlintWorld;

    /// A far ring's recipe is watched (#1945), though the ring is nobody's
    /// ground: found by its component, kept apart from the terrains, one
    /// watch a recipe whichever made what. A terrain that isn't the
    /// ground's (a streamed tile not in) is watched too (#1950), and an
    /// entity with no spec isn't.
    #[test]
    fn a_far_rings_recipe_is_watched_beside_the_grounds() {
        let dir = std::env::temp_dir().join(format!("flint-watch-far-{}", std::process::id()));
        std::fs::create_dir_all(dir.join("land")).unwrap();
        for name in ["peaks", "hill"] {
            std::fs::write(
                dir.join(format!("land/{name}.terrain.toml")),
                format!("[meta]\nname = \"{name}\"\n"),
            )
            .unwrap();
        }
        let project = flint_core::project::Project::for_scene(&dir.join("far.scene.toml"));

        let mut world = FlintWorld::new();
        let mut spawn = |name: &str, terrain: &str| {
            let id = world.spawn(name).unwrap();
            let data: toml::Value = toml::from_str(terrain).unwrap();
            world.set_component(id, comp::TERRAIN, data).unwrap();
            id
        };
        let hill = spawn("hill", "spec = \"land/hill.terrain.toml\"");
        let peaks = spawn("peaks", "spec = \"land/peaks.terrain.toml\"\nfar = true");
        let ridge = spawn("ridge", "spec = \"land/hill.terrain.toml\"\nfar = true");
        let out = spawn("out", "spec = \"land/hill.terrain.toml\"");
        let _bare = spawn("bare", "far = true");

        let watches = SpecWatch::of(&world, &project, &dir);
        let of = |file: &str| {
            let watch = watches
                .iter()
                .find(|w| w.path.ends_with(file))
                .unwrap_or_else(|| panic!("{file} is watched"));
            (watch.terrains.len(), watch.entities().collect::<Vec<_>>())
        };
        assert_eq!(watches.len(), 2);
        assert_eq!(of("hill.terrain.toml"), (2, vec![hill, out, ridge]));
        assert_eq!(of("peaks.terrain.toml"), (0, vec![peaks]));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
