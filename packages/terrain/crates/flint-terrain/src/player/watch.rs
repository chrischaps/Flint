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

use crate::components as comp;
use crate::far::FarRing;
use crate::player::{Streamer, TerrainGround};
use crate::scene::build_terrain;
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
    /// The terrains made from it, entity and name: one, or a range's tiles,
    /// streamed or not.
    terrains: Vec<(EntityId, String)>,
    path: PathBuf,
    stamp: Option<Stamp>,
    frames: u32,
    job: Option<JoinHandle<Result<Recipe, String>>>,
}

impl SpecWatch {
    /// A watch for each recipe the scene's terrains are made from, when the
    /// player watches files (not under `--no-hot-reload`): every terrain
    /// naming it, not only those the bind built (#1950: a streamed tile
    /// out at the bind comes in later). A far ring isn't one: it stands on
    /// no ground and is built round the others (#1945).
    pub fn all(ctx: &SceneCtx) -> Vec<Self> {
        if file_watch::mode() == file_watch::Mode::Off {
            return Vec::new();
        }
        let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
        let mut watches: Vec<Self> = Vec::new();
        for entity in ctx.world.all_entities() {
            let view = ctx.world.view(entity.id, comp::TERRAIN);
            if !view.exists() || FarRing::of(&view).is_some() {
                continue;
            }
            let Some(Ok(path)) = source::spec_path(&view, ctx.project, scene_dir) else {
                continue;
            };
            let terrain = (entity.id, entity.name.clone());
            match watches.iter_mut().find(|w| w.path == path) {
                Some(watch) => watch.terrains.push(terrain),
                None => watches.push(Self {
                    terrains: vec![terrain],
                    stamp: file_watch::stamp(&path),
                    path,
                    frames: 0,
                    job: None,
                }),
            }
        }
        watches
    }

    /// The terrains made from it.
    pub fn entities(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.terrains.iter().map(|(id, _)| *id)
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
        let seed = ctx
            .world
            .view(self.terrains[0].0, comp::TERRAIN)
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
    /// or left as they were: each that doesn't stream, and each streamed
    /// tile that is in now (#1950). A streamed tile on its way in starts
    /// over from the new recipe, and one out reads it when it comes in.
    fn build(
        &self,
        result: Result<Recipe, String>,
        ctx: &mut StageCtx,
        mut streamer: Option<&mut Streamer>,
    ) -> Option<SpecSource> {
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
        // Every terrain made first, so a recipe that no longer cuts leaves
        // them all as they were
        let mut made = Vec::with_capacity(now.len());
        for (entity, _) in &now {
            let view = ctx.world.view(*entity, comp::TERRAIN);
            match made_from(&view, Some(recipe.clone()), ctx.project, scene_dir) {
                Ok(terrain) => made.push(terrain),
                Err(e) => {
                    tracing::warn!("[terrain] {shown}: {e}; the terrain stays as it was");
                    return None;
                }
            }
        }
        if ctx.renderer.is_none() || ctx.gpu.is_none() {
            return None;
        }
        // A tile's work under way read the recipe before the save: it
        // starts over (before the ground is read, since one arriving is
        // taken off it)
        let entities: Vec<EntityId> = self.entities().collect();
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
        if now.is_empty() {
            if moved {
                let ground = ctx.resources.get::<SceneGround>();
                ctx.script.set_module_state(TerrainGround::of(ground));
            }
            return Some(source);
        }
        let (Some(renderer), Some((device, queue))) = (ctx.renderer.as_deref_mut(), ctx.gpu) else {
            return None;
        };
        let mut gone = Vec::new();
        let mut grids = Vec::new();
        let mut ground = ctx
            .resources
            .get::<SceneGround>()
            .cloned()
            .unwrap_or(SceneGround { tiles: Vec::new() });
        for ((entity, name), made) in now.into_iter().zip(made) {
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
            );
            let loaded = build_terrain(renderer, device, queue, ctx.world, *entity, name, made);
            let tile = loaded.ground();
            grids.push(SurfaceGrid::of_ground(&tile));
            ground.put(tile);
            // A streamed tile's trees are the ones it despawns when it goes
            if let Some(streamer) = streamer.as_deref_mut() {
                streamer.rebuilt(*entity, ctx.world);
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
