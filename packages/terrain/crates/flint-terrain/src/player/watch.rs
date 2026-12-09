//! A terrain made from its recipe, rebaked when the recipe is saved (#1697).
//!
//! The subsystem keeps a [`SpecWatch`] for each recipe the scene's terrains
//! name: one for a terrain of its own, one for a range's every tile (#1888),
//! which a save rebuilds together. At `Stage::PreScripts` it asks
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
//! so it isn't in the `SceneGround` the other watches start from, and is
//! found by its component (`far = true`). A save rebakes it on the same
//! thread and builds it again through [`build_far`], round the rim the
//! bind kept in the terrain feature ([`Rim`](crate::far::Rim): the whole
//! range's border, tiles in or not), in place of the one drawn; the ground,
//! the heights and physics' surfaces don't move.

use crate::components as comp;
use crate::far::FarRing;
use crate::player::TerrainGround;
use crate::render::TerrainFeature;
use crate::scene::{build_far, build_terrain};
use crate::source::{self, made_from, Recipe, SpecSource};
use flint_core::file_watch::{self, Stamp};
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
    /// The terrains made from it, entity and name: one, or a range's tiles.
    terrains: Vec<(EntityId, String)>,
    /// The far rings made from it (#1945), entity and name.
    rings: Vec<(EntityId, String)>,
    path: PathBuf,
    stamp: Option<Stamp>,
    frames: u32,
    job: Option<JoinHandle<Result<Recipe, String>>>,
}

impl SpecWatch {
    /// A watch for each recipe the binder made the scene's terrains and
    /// far rings from, when the player watches files (not under
    /// `--no-hot-reload`).
    pub fn all(ctx: &SceneCtx) -> Vec<Self> {
        if file_watch::mode() == file_watch::Mode::Off {
            return Vec::new();
        }
        let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
        Self::of(
            ctx.world,
            ctx.resources.get::<SceneGround>(),
            ctx.project,
            scene_dir,
        )
    }

    /// The watches of `ground`'s terrains and of `world`'s far rings, one
    /// a recipe, whether or not anything is watching files.
    fn of(
        world: &flint_ecs::FlintWorld,
        ground: Option<&SceneGround>,
        project: &flint_core::project::Project,
        scene_dir: &Path,
    ) -> Vec<Self> {
        let terrains = ground
            .into_iter()
            .flat_map(|g| &g.tiles)
            .map(|tile| (tile.entity, tile.name.clone(), false));
        // A far ring is nobody's ground: found by its component
        let rings = world
            .all_entities()
            .into_iter()
            .filter(|e| FarRing::of(&world.view(e.id, comp::TERRAIN)).is_some())
            .map(|e| (e.id, e.name, true));
        let mut watches: Vec<Self> = Vec::new();
        for (entity, name, far) in terrains.chain(rings) {
            let view = world.view(entity, comp::TERRAIN);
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
                watch.rings.push((entity, name));
            } else {
                watch.terrains.push((entity, name));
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
    /// (every [`POLL_FRAMES`]) a changed spec sent to be baked.
    pub fn poll(&mut self, ctx: &mut StageCtx) -> Option<SpecSource> {
        if self.job.as_ref().is_some_and(|job| job.is_finished()) {
            let job = self.job.take().expect("checked above");
            let result = job
                .join()
                .unwrap_or_else(|_| Err("the bake panicked".to_string()));
            return self.build(result, ctx);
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
        self.job = Some(std::thread::spawn(move || {
            Recipe::bake(&path, seed, disk.as_deref())
        }));
        None
    }

    /// The terrains built again from the new recipe (which it hands back),
    /// or left as they were.
    fn build(&self, result: Result<Recipe, String>, ctx: &mut StageCtx) -> Option<SpecSource> {
        let shown = flint_core::project::shown(&self.path);
        let recipe = match result {
            Ok(recipe) => recipe,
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
        // Every terrain made first, so a recipe that no longer cuts leaves
        // them all as they were
        let mut made = Vec::with_capacity(self.terrains.len() + self.rings.len());
        for (entity, _) in self.terrains.iter().chain(&self.rings) {
            let view = ctx.world.view(*entity, comp::TERRAIN);
            match made_from(&view, Some(recipe.clone()), ctx.project, scene_dir) {
                Ok(terrain) => made.push(terrain),
                Err(e) => {
                    tracing::warn!("[terrain] {shown}: {e}; the terrain stays as it was");
                    return None;
                }
            }
        }
        let (Some(renderer), Some((device, queue))) = (ctx.renderer.as_deref_mut(), ctx.gpu) else {
            return None;
        };
        let rings = made.split_off(self.terrains.len());
        // The far rings (#1945), round the rim the bind kept: drawn, and
        // nobody's ground, so nothing else moves for them
        let rim = renderer
            .feature::<TerrainFeature>()
            .and_then(|f| f.rim().cloned());
        for ((entity, name), made) in self.rings.iter().zip(rings) {
            let Some(far) = FarRing::of(&ctx.world.view(*entity, comp::TERRAIN)) else {
                continue;
            };
            if build_far(
                renderer,
                device,
                queue,
                ctx.world,
                *entity,
                name,
                made,
                far,
                rim.as_ref(),
            )
            .is_some()
            {
                tracing::info!(target: "player", "[terrain] far ring '{name}' rebuilt from {words}");
            }
        }
        if self.terrains.is_empty() {
            return Some(source);
        }
        let mut gone = Vec::new();
        let mut grids = Vec::new();
        let mut ground = ctx
            .resources
            .get::<SceneGround>()
            .cloned()
            .unwrap_or(SceneGround { tiles: Vec::new() });
        for ((entity, name), made) in self.terrains.iter().zip(made) {
            // What grows on it, again (#1825): the old placements despawned
            // (their bodies with them, below), the new ones spawned, whose
            // models the player loads this frame as any spawn's and whose
            // bodies physics makes at its next sync
            for id in crate::scatter::scattered_children(ctx.world, *entity, name) {
                gone.extend(ctx.world.despawn(id).unwrap_or_default());
            }
            let report = crate::scene::scatter(ctx.world, *entity, name, &made, scene_dir);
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
                false,
            );
            let loaded = build_terrain(renderer, device, queue, ctx.world, *entity, name, made);
            let tile = loaded.ground();
            grids.push(SurfaceGrid::of_ground(&tile));
            ground.put(tile);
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
    use crate::{Heightmap, Terrain, TerrainConfig};
    use flint_ecs::FlintWorld;

    /// A far ring's recipe is watched (#1945), though the ring is nobody's
    /// ground: found by its component, beside the ground's terrains, one
    /// watch a recipe whichever made what. A terrain that isn't the
    /// ground's (a tile not in) isn't watched here, as before (#1950).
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
        let _out = spawn("out", "spec = \"land/hill.terrain.toml\"");
        let _bare = spawn("bare", "far = true");

        // The ground: the hill alone
        let config = TerrainConfig::default();
        let hm = Heightmap::from_raw(vec![0.0; 9], 3, 3);
        let tile = Terrain::generate(&hm, &config).ground(hill, "hill", &config, [0.0; 3], None);
        let ground = SceneGround::one(tile);

        let watches = SpecWatch::of(&world, Some(&ground), &project, &dir);
        let of = |file: &str| {
            let watch = watches
                .iter()
                .find(|w| w.path.ends_with(file))
                .unwrap_or_else(|| panic!("{file} is watched"));
            (watch.terrains.len(), watch.entities().collect::<Vec<_>>())
        };
        assert_eq!(watches.len(), 2);
        assert_eq!(of("hill.terrain.toml"), (1, vec![hill, ridge]));
        assert_eq!(of("peaks.terrain.toml"), (0, vec![peaks]));

        // With no ground at all (a scene of a ring alone), the rings still are
        let alone = SpecWatch::of(&world, None, &project, &dir);
        let rings: Vec<_> = alone.iter().flat_map(|w| w.entities()).collect();
        assert_eq!(rings.len(), 2);
        assert!(rings.contains(&peaks) && rings.contains(&ridge));
        let _ = std::fs::remove_dir_all(&dir);
    }
}
