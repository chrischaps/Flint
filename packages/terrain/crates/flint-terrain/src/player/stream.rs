//! A range's tiles streamed in and out as the camera moves (#1889).
//!
//! The subsystem keeps a [`Streamer`] for the scene's terrains that say
//! `load_radius` (the bind built the ones near the camera, and left the
//! rest). Each frame, at `Stage::PreScripts`, with the camera where the
//! last frame left it:
//!
//! 1. **Decide**: a tile within its load radius of the camera that isn't
//!    in is wanted; one past its unload radius goes ([`Radii::keeps`]).
//! 2. **Bake**: the nearest wanted tile's work ([`TileWork`]: the recipe
//!    baked or the cache's answer, the tile cut, its chunks, their levels,
//!    its ground and its scatter placed) runs on a thread of its own, one
//!    tile at a time, so two tiles never bake one range twice. On the web,
//!    where threads aren't assumed, it runs a slice a frame here.
//! 3. **Arrive**: its ground first (the `SceneGround` tile, its
//!    heightfield through the kernel's `Surfaces`, the `terrain` module's
//!    heights), then its chunks staged into the renderer a share a frame
//!    and drawn from the frame the last is up (`TerrainFeature::commit`).
//! 4. **Trees** (#1974): every tile in keeps its trees as a [`Forest`] of
//!    patches, and only the patches within reach of the camera are spawned
//!    (a share a frame, whose bodies physics makes at its next sync); past
//!    it a tree is its card alone, drawn with no entity. A patch the camera
//!    leaves behind is despawned a share a frame. A tile in at the bind
//!    spawned only the patches near the camera there and handed the rest
//!    over (#2382, `forest::hand_over`); a forest adopted whole (a rebake,
//!    or a host whose bind spawned every tree) lets every patch past reach
//!    go in the next frame, not a share a frame.
//! 5. **Leave**: its chunks and maps out of the renderer, its ground and
//!    heightfield gone, its trees despawned a share a frame (their bodies
//!    named in `Surfaces::gone`).
//!
//! 6. **Gaps**: where a tile's ground isn't in ([`GroundGaps`], every
//!    tile but those arriving and in), for physics to hold still what
//!    stands there until it is (#1975): a body the camera leaves behind
//!    would otherwise fall through the world once its tile went.
//!
//! 7. **Holds** (#1990): a tile within a script's held point's radius
//!    ([`HeldPoint`], `terrain_hold`) is wanted and kept as one within the
//!    camera's radius is, and comes first in the bake queue, nearest its
//!    point first; [`Streamer::ready_at`] is whether a point's ground is
//!    in. Its trees' patches within the hold's radius are spawned as the
//!    camera's within reach are (#2268), so a body there meets the trunks.
//!
//! Steps 2 to 5 share [`FRAME_BUDGET_MS`] a frame. Two things skip the
//! budget: the tile the camera stands on, which is finished in the frame
//! it is needed (a cold start, a cut to another valley: a hitch once,
//! never ground missing underfoot), as is a patch of trees already within
//! reach; and a host that must be the same every run, a capture or a
//! stepped clock (`flint playtest`, `--frame-step`), where every tile is
//! baked, uploaded and spawned in the frame it is decided, so a run is the
//! same bytes twice.

use crate::player::forest::{self, Forest, Wanted};
use crate::player::hold::HeldPoint;
use crate::player::TerrainGround;
use crate::render::{TerrainFeature, TerrainSplat};
use crate::stream::{Footprint, Radii, TileBake, TileOrder, TileWork};
use flint_core::components as comp;
use flint_core::{EntityId, Transform, Vec3};
use flint_package::bind::SceneGround;
use flint_package::surfaces::{GroundGap, GroundGaps, ShapeMaker, SurfaceGrid, Surfaces};
use flint_package::{SceneCtx, StageCtx};
use std::path::{Path, PathBuf};

/// Milliseconds a frame streaming may spend on the main thread: uploads,
/// spawns and despawns. A tile of 1,024 chunks comes up in a few dozen
/// frames, well inside the time a camera takes to cross the band between
/// its load and its unload radius.
pub const FRAME_BUDGET_MS: f64 = 0.5;

/// Trees despawned a frame while a tile goes: physics removes their bodies
/// on the same frame.
pub const TREES_PER_FRAME: usize = 64;

/// What a spawned tree costs after the stream's stage is done with it,
/// which the budget's clock never sees: the renderer's first look at it
/// (its binds, its draws, its instance slot) and physics making its body
/// and capsule and the broad phase taking them in, the step that follows.
/// Measured on the streaming bench (#1949, release): 64 trees cost the
/// frame about 2 ms past their 0.3 ms of spawning (extraction 0.7-0.9,
/// `sync_in` 0.3-0.4, the step 0.5-0.6). So each tree is charged this
/// against [`FRAME_BUDGET_MS`] as it is spawned, and a tile's trees come
/// in about a dozen a frame.
pub const TREE_AFTER_MS: f64 = 0.03;

/// Trees spawned between two looks at the clock.
const TREE_BATCH: usize = 4;

/// A tile streams this way: where it lies, how near it must be, and where
/// it is in coming and going.
struct Streamed {
    entity: EntityId,
    name: String,
    radii: Radii,
    footprint: Footprint,
    state: State,
}

enum State {
    /// Not in, and not wanted.
    Out,
    /// Within its load radius, waiting for the one worker.
    Wanted,
    Baking(Job),
    Arriving(Box<Arrival>),
    /// Drawn and stood on; its trees spawned by patch near the camera.
    In {
        forest: Box<Forest>,
        /// Its rock's pieces (#2279): spawned whole when it comes in,
        /// despawned when it goes. Its rock's meshes are drawn whatever it
        /// is, from the bind, and are not among them.
        rock: Vec<EntityId>,
    },
    /// Its work failed (said once): nothing of it is in, and it isn't
    /// tried again until it leaves and is wanted again.
    Failed,
}

impl State {
    /// Whether it counts as in for the radii: anything but out, and
    /// wanted only while it waits.
    fn resident(&self) -> bool {
        !matches!(self, State::Out | State::Wanted)
    }
}

/// A tile made, and its heightfield's grid for physics: made beside it
/// on the worker, a copy of its heights the frame never makes.
type Made = Result<(TileBake, SurfaceGrid), String>;

/// A tile's work with its grid, and the grid's collider shape when
/// physics lent its `ShapeMaker`.
fn made(order: TileOrder, shaper: Option<ShapeMaker>) -> Made {
    TileWork::run(order).map(|bake| with_grid(bake, shaper))
}

fn with_grid(bake: TileBake, shaper: Option<ShapeMaker>) -> (TileBake, SurfaceGrid) {
    let mut grid = SurfaceGrid::of_ground(&bake.ground);
    grid.shape = shaper.and_then(|make| (make.0)(&grid));
    (bake, grid)
}

enum Job {
    #[cfg(not(target_arch = "wasm32"))]
    Thread(std::thread::JoinHandle<Made>),
    /// On the web (or with no thread to be had): the work a slice a frame.
    Slices(Box<TileWork>, Option<ShapeMaker>),
}

impl Job {
    /// Its tile, waiting for it to be done.
    fn finish(self) -> Made {
        match self {
            #[cfg(not(target_arch = "wasm32"))]
            Job::Thread(handle) => handle
                .join()
                .unwrap_or_else(|_| Err("the tile's work panicked".into())),
            Job::Slices(mut work, shaper) => loop {
                if let Some(done) = work.step(None) {
                    return done.map(|bake| with_grid(bake, shaper));
                }
            },
        }
    }
}

/// A tile on its way in: its ground is in, its chunks come.
struct Arrival {
    bake: TileBake,
    /// Its material made and its splat and chunks being staged into the
    /// renderer, the splat's rows first.
    staged: bool,
    next_row: u32,
    next_chunk: usize,
    /// Drawn (or there is no renderer to draw it).
    committed: bool,
}

/// The scene's streamed terrains, and the trees of those that left, still
/// to despawn.
pub struct Streamer {
    tiles: Vec<Streamed>,
    /// Everything in the frame it is decided: a capture.
    lockstep: bool,
    scene_dir: PathBuf,
    leaving: Vec<EntityId>,
    /// A tile's whole forest was adopted (a rebake's, or a bind that
    /// spawned every tree) and no frame has weighed it yet: the next
    /// despawns every tree past reach at once (#2382), not
    /// [`TREES_PER_FRAME`] a frame, which thinned SkiMountain's 81,000 for
    /// minutes at 3 fps.
    settle: bool,
    /// Where what a tile no longer needs is freed.
    retire: Retire,
    /// The points scripts hold in (#1990), as the frame began.
    holds: Vec<HeldPoint>,
}

/// How many of a scene's streamed tiles are where (#1990): what the
/// Terrain panel shows, put in the run's resources each frame.
#[derive(Debug, Default, Clone, Copy, PartialEq, Eq)]
pub struct StreamCounts {
    pub tiles: usize,
    /// In, or arriving: their ground is in.
    pub ground_in: usize,
    /// Wanted or being made: on their way.
    pub coming: usize,
    /// Kept in by a script's hold (whatever the camera says).
    pub held: usize,
    /// The holds scripts made.
    pub holds: usize,
}

impl Streamer {
    /// The scene's terrains that stream (their `load_radius`), each in or
    /// out as the bind left it: in when it is a tile of the ground the host
    /// kept. `None` for a scene with none.
    pub fn of(ctx: &SceneCtx) -> Option<Self> {
        let scene_dir = Path::new(ctx.scene_path).parent().unwrap_or(Path::new(""));
        let ground = ctx.resources.get::<SceneGround>();
        let mut tiles = Vec::new();
        let mut settle = false;
        for entity in ctx.world.all_entities() {
            let view = ctx.world.view(entity.id, crate::components::TERRAIN);
            let Some(radii) = view.exists().then(|| Radii::of(&view)).flatten() else {
                continue;
            };
            let position = ctx
                .world
                .view(entity.id, comp::TRANSFORM)
                .vec3("position", [0.0; 3]);
            let footprint = match crate::source::footprint(&view, ctx.project, scene_dir, position)
            {
                Ok(footprint) => footprint,
                // Said by the bind, which made it to say so
                Err(_) => continue,
            };
            let state = if ground.is_some_and(|g| g.tile_of(entity.id).is_some()) {
                let spec = crate::source::spec_path(&view, ctx.project, scene_dir)
                    .and_then(|path| path.ok())
                    .and_then(|path| crate::source::SpecSource::read(&path).ok());
                let trees = crate::scatter::scattered_children(ctx.world, entity.id, &entity.name);
                let spec = spec.as_ref().map(|s| &s.spec);
                // The bind spawned its trees near the camera and handed the
                // rest over (#2382); a host that spawned them all leaves
                // them to be adopted, and those past reach go the next frame
                let forest = forest::take_handed(entity.id, &entity.name).unwrap_or_else(|| {
                    settle = true;
                    Forest::adopt(ctx.world, &entity.name, spec, position, &trees)
                });
                State::In {
                    forest: Box::new(forest),
                    rock: rock_pieces(ctx.world, &entity.name, spec, &trees),
                }
            } else {
                State::Out
            };
            tiles.push(Streamed {
                entity: entity.id,
                name: entity.name.clone(),
                radii,
                footprint,
                state,
            });
        }
        (!tiles.is_empty()).then(|| Self {
            tiles,
            lockstep: ctx.capture.is_some(),
            scene_dir: scene_dir.to_path_buf(),
            leaving: Vec::new(),
            settle,
            retire: Retire::new(),
            holds: Vec::new(),
        })
    }

    /// The points scripts hold in now (#1990): read by the frame's
    /// decision and its bake queue. Rewritten in place.
    pub fn set_holds(&mut self, points: impl Iterator<Item = HeldPoint>) {
        self.holds.clear();
        self.holds.extend(points);
    }

    /// How near tile `i` is to the nearest point holding it: `None` when
    /// no hold reaches it.
    fn held(&self, i: usize) -> Option<f32> {
        let footprint = &self.tiles[i].footprint;
        self.holds
            .iter()
            .map(|h| (footprint.distance(h.x, h.z), h.radius))
            .filter(|(d, radius)| d <= radius)
            .map(|(d, _)| d)
            .min_by(f32::total_cmp)
    }

    /// Whether the ground at (x, z) is in (#1990): no streamed tile under
    /// the point is out, wanted, being made or failed. A point on a tile
    /// arriving is in (its ground came first), as is one off every
    /// streamed tile. What `terrain_ready_at` and a hold's event say: the
    /// opposite of what [`publish_gaps`](Self::publish_gaps) hands physics.
    pub fn ready_at(&self, x: f32, z: f32) -> bool {
        !self
            .tiles
            .iter()
            .any(|t| t.footprint.holds(x, z) && !ground_in(&t.state))
    }

    /// How many tiles are where, with `holds` holds made.
    pub fn counts(&self, holds: usize) -> StreamCounts {
        StreamCounts {
            tiles: self.tiles.len(),
            ground_in: self.tiles.iter().filter(|t| ground_in(&t.state)).count(),
            coming: self
                .tiles
                .iter()
                .filter(|t| matches!(t.state, State::Wanted | State::Baking(_)))
                .count(),
            held: (0..self.tiles.len())
                .filter(|&i| self.held(i).is_some())
                .count(),
            holds,
        }
    }

    /// Where the ground isn't in now (#1975): each tile whose heightfield
    /// isn't in physics' world (out, wanted, baking or failed; an arriving
    /// tile's ground came first), as the plan it covers, put in the run's
    /// resources for physics to hold still what stands there. Rewritten in
    /// place: no allocation once the list has its room.
    pub fn publish_gaps(&self, resources: &mut flint_package::Resources) {
        let gaps = &mut resources.get_or_insert_with(GroundGaps::default).gaps;
        gaps.clear();
        gaps.extend(
            self.tiles
                .iter()
                .filter(|t| !ground_in(&t.state))
                .map(|t| GroundGap {
                    entity: t.entity,
                    min: t.footprint.min,
                    max: t.footprint.max,
                }),
        );
    }

    /// The tiles in now, by entity: what a test reads.
    pub fn resident(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.tiles
            .iter()
            .filter(|t| matches!(t.state, State::In { .. }))
            .map(|t| t.entity)
    }

    /// One frame's streaming, with the camera where the last frame left it.
    pub fn frame(&mut self, ctx: &mut StageCtx) {
        let start = web_time::Instant::now();
        let lockstep = self.lockstep || ctx.clock.frame_step.is_some();
        let budget = |start: &web_time::Instant| {
            (!lockstep).then(|| (FRAME_BUDGET_MS - elapsed_ms(start)).max(0.0))
        };
        let eye = ctx.camera.position;
        let mut ground_moved = false;

        // 1. What comes and what goes: one tile a frame goes (a going tile
        // can wait; two at once, a column's north and south tiles, were
        // twice the frame's share and physics removing two heightfields)
        // A tile a script holds (#1990) is kept as one within the camera's
        // radius is
        let mut left = false;
        for i in 0..self.tiles.len() {
            let held = self.held(i).is_some();
            let tile = &mut self.tiles[i];
            let distance = tile.footprint.distance(eye.x, eye.z);
            let present = !matches!(tile.state, State::Out);
            let keeps = held || tile.radii.keeps(tile.state.resident(), distance);
            match (present, keeps) {
                (false, true) => tile.state = State::Wanted,
                (true, false) if lockstep || !left || !tile.state.resident() => {
                    left |= tile.state.resident();
                    ground_moved |= self.leave(i, ctx);
                }
                _ => {}
            }
        }

        // 2. The work: the first wanted tile to the one worker (a held one,
        // nearest its point, else the nearest the camera, #1990), the one
        // underfoot now, or every one now in a lockstep host
        let mut working = self
            .tiles
            .iter()
            .any(|t| matches!(t.state, State::Baking(_)));
        let mut wanted: Vec<usize> = (0..self.tiles.len())
            .filter(|&i| matches!(self.tiles[i].state, State::Wanted))
            .collect();
        let queue: Vec<_> = wanted
            .iter()
            .map(|&i| {
                let eye_distance = self.tiles[i].footprint.distance(eye.x, eye.z);
                (self.held(i), eye_distance)
            })
            .collect();
        wanted = bake_order(&queue).into_iter().map(|k| wanted[k]).collect();
        let underfoot = |t: &Streamed| t.footprint.holds(eye.x, eye.z);
        // Tiles whose ground came in this frame: their upload waits for the
        // next, unless they can't wait
        let mut fresh = Vec::new();
        for i in wanted {
            let shaper = ctx.resources.get::<ShapeMaker>().copied();
            if lockstep || underfoot(&self.tiles[i]) {
                let done = made(self.order(i, ctx), shaper);
                ground_moved |= self.baked(i, done, ctx);
                fresh.push(i);
            } else if !working {
                let order = self.order(i, ctx);
                self.tiles[i].state = State::Baking(start_job(order, shaper));
                working = true;
            }
        }

        // 3. Work that finished (or the web's slice), and arrivals
        let mut arrived = false;
        for i in 0..self.tiles.len() {
            let urgent = lockstep || underfoot(&self.tiles[i]);
            let mut done = None;
            let finished = match &mut self.tiles[i].state {
                State::Baking(_) if urgent => true,
                #[cfg(not(target_arch = "wasm32"))]
                State::Baking(Job::Thread(handle)) => handle.is_finished(),
                State::Baking(Job::Slices(work, shaper)) => {
                    let shaper = *shaper;
                    done = work
                        .step(budget(&start))
                        .map(|d| d.map(|bake| with_grid(bake, shaper)));
                    false
                }
                _ => false,
            };
            if finished {
                if let State::Baking(job) = std::mem::replace(&mut self.tiles[i].state, State::Out)
                {
                    done = Some(job.finish());
                }
            }
            if let Some(done) = done {
                ground_moved |= self.baked(i, done, ctx);
                fresh.push(i);
            }
            if matches!(self.tiles[i].state, State::Arriving(_)) {
                let budget = if urgent { None } else { budget(&start) };
                if urgent || (!arrived && budget != Some(0.0) && !fresh.contains(&i)) {
                    self.arrive(i, budget, ctx);
                    // One tile's upload a frame: two shared the budget
                    // badly, each taking its first step whatever was left
                    arrived = !urgent;
                }
            }
        }

        // 4. The trees of the tiles in, by patch near the camera
        self.trees(budget(&start), ctx);

        // 5. The trees of tiles that left, and of patches left behind; all
        // of them in the frame after a whole forest was adopted (#2382):
        // that many, paced, cost every frame physics and the renderer's
        // sync until the last went
        let settle = std::mem::take(&mut self.settle);
        self.despawn(if settle { None } else { budget(&start) }, ctx);

        if ground_moved {
            let ground = ctx.resources.get::<SceneGround>();
            ctx.script.set_module_state(TerrainGround::of(ground));
        }
    }

    /// What tile `i`'s work is handed: its component as it is now.
    fn order(&self, i: usize, ctx: &StageCtx) -> TileOrder {
        let tile = &self.tiles[i];
        TileOrder {
            entity: tile.entity,
            name: tile.name.clone(),
            component: ctx
                .world
                .get_component(tile.entity, crate::components::TERRAIN)
                .cloned()
                .unwrap_or_else(|| toml::Value::Table(Default::default())),
            position: ctx
                .world
                .view(tile.entity, comp::TRANSFORM)
                .vec3("position", [0.0; 3]),
            project: ctx.project.clone(),
            scene_dir: self.scene_dir.clone(),
        }
    }

    /// Tile `i`'s work came back: its ground in at once, the rest to come
    /// (or said, when it failed). Whether the ground moved.
    fn baked(&mut self, i: usize, done: Made, ctx: &mut StageCtx) -> bool {
        flint_core::scope!("terrain::stream::ground");
        let tile = &mut self.tiles[i];
        let (bake, grid) = match done {
            Ok(made) => made,
            Err(e) => {
                tracing::warn!("Terrain '{}': {e}; it doesn't stream in", tile.name);
                tile.state = State::Failed;
                return false;
            }
        };
        let surfaces = ctx.resources.get_or_insert_with(Surfaces::default);
        surfaces.grids.retain(|g| g.entity != grid.entity);
        surfaces.grids.push(grid);
        match ctx.resources.get_mut::<SceneGround>() {
            Some(ground) => ground.put(bake.ground.clone()),
            None => {
                ctx.resources.insert(SceneGround {
                    tiles: vec![bake.ground.clone()],
                    stand_ins: Vec::new(),
                });
            }
        }
        tile.state = State::Arriving(Box::new(Arrival {
            bake,
            staged: false,
            next_row: 0,
            next_chunk: 0,
            committed: false,
        }));
        true
    }

    /// Tile `i`'s arrival, within `budget_ms` (`None`: all of it): its
    /// chunks into the renderer, then in, its trees to come by patch.
    fn arrive(&mut self, i: usize, budget_ms: Option<f64>, ctx: &mut StageCtx) {
        let start = web_time::Instant::now();
        let left = |start: &web_time::Instant| budget_ms.map(|b| (b - elapsed_ms(start)).max(0.0));
        let tile = &mut self.tiles[i];
        let State::Arriving(arrival) = &mut tile.state else {
            return;
        };
        if !arrival.committed {
            arrival.committed = upload(arrival, left(&start), ctx, &self.retire);
            if arrival.committed {
                let bake = &arrival.bake;
                let from = bake
                    .made
                    .recipe
                    .as_ref()
                    .map(|r| format!(" from {}", r.words()))
                    .unwrap_or_default();
                tracing::info!(
                    "Terrain '{}' streamed in{from}: {} chunks, made in {:.0} ms",
                    tile.name,
                    bake.terrain.chunks.len(),
                    bake.ms
                );
            }
        }
        if !arrival.committed {
            return;
        }
        // Its trees, none spawned yet: they come by patch from this frame's
        // tree pass. They stand from the entity's place (a tile's offset is
        // in their positions)
        let origin = ctx
            .world
            .view(tile.entity, comp::TRANSFORM)
            .vec3("position", [0.0; 3]);
        let spec = arrival.bake.made.recipe.as_ref().map(|r| &r.source.spec);
        let forest = match (arrival.bake.scatter.take(), spec) {
            (Some((scattered, models)), Some(spec)) => {
                Forest::of(spec, scattered.placements, &models, origin)
            }
            _ => Forest::adopt(ctx.world, &tile.name, None, origin, &[]),
        };
        // Its rock's pieces, whole (#2279): a few dozen colliders, so a
        // body meets the whole wall from the frame its ground is drawn.
        // The meshes the bind put up stay; a host that put none (no
        // renderer then) gets them now
        let rock = {
            flint_core::scope!("terrain::stream::rock");
            let draw = match (ctx.renderer.as_deref_mut(), ctx.gpu) {
                (Some(renderer), Some((device, queue))) => Some((renderer, device, queue)),
                _ => None,
            };
            crate::scene::rock_parts(
                ctx.world,
                tile.entity,
                &tile.name,
                &arrival.bake.made,
                draw,
                true,
            )
            .map(|(_, piece_ids)| piece_ids)
            .unwrap_or_default()
        };
        let State::Arriving(arrival) = std::mem::replace(
            &mut tile.state,
            State::In {
                forest: Box::new(forest),
                rock,
            },
        ) else {
            unreachable!("arriving above");
        };
        // Its chunks and levels went as they were uploaded; what is left is
        // a few maps
        self.retire.send(arrival);
    }

    /// Whether `entity` is one of the streamed tiles, and in now: `None`
    /// for a terrain that doesn't stream.
    pub(super) fn is_in(&self, entity: EntityId) -> Option<bool> {
        self.tiles
            .iter()
            .find(|t| t.entity == entity)
            .map(|t| matches!(t.state, State::In { .. }))
    }

    /// The recipe of `entities` was saved and baked again (#1950): each of
    /// them whose work is under way starts over from it (its thread's
    /// work runs on and is dropped; one arriving is taken out as it would
    /// leave), and one that failed is tried again. Each is wanted again
    /// while it is within its radius, and its work reads the recipe as it
    /// is now. Whether the ground moved.
    pub(super) fn start_over(&mut self, entities: &[EntityId], ctx: &mut StageCtx) -> bool {
        let mut moved = false;
        for i in 0..self.tiles.len() {
            if !entities.contains(&self.tiles[i].entity) {
                continue;
            }
            match self.tiles[i].state {
                State::Baking(_) | State::Arriving(_) => {
                    moved |= self.take_out(i, ctx);
                    let tile = &mut self.tiles[i];
                    tile.state = State::Wanted;
                    tracing::info!("Terrain '{}' starts over from its saved recipe", tile.name);
                }
                State::Failed => self.tiles[i].state = State::Out,
                State::Out | State::Wanted | State::In { .. } => {}
            }
        }
        moved
    }

    /// `entity`, a tile that is in, was built again by the watch (#1950):
    /// its trees are the ones spawned then (every one, of its recipe as
    /// saved, `spec`), which go by patch as any tile's do (#1974), those
    /// past reach all in the next frame (#2382), and all when it goes.
    pub(super) fn rebuilt(
        &mut self,
        entity: EntityId,
        world: &flint_ecs::FlintWorld,
        spec: Option<&crate::spec::TerrainSpec>,
    ) {
        if let Some(tile) = self.tiles.iter_mut().find(|t| t.entity == entity) {
            if let State::In { forest, rock } = &mut tile.state {
                let trees = crate::scatter::scattered_children(world, entity, &tile.name);
                let origin = world
                    .view(entity, comp::TRANSFORM)
                    .vec3("position", [0.0; 3]);
                let old = std::mem::replace(
                    forest,
                    Box::new(Forest::adopt(world, &tile.name, spec, origin, &trees)),
                );
                self.retire.send(old);
                self.settle = true;
                *rock = rock_pieces(world, &tile.name, spec, &trees);
            }
        }
    }

    /// The trees of every tile in, by patch (#1974): those of patches the
    /// camera and every hold have left behind to `leaving`, those within
    /// reach of the camera or a hold's radius (#2268) spawned, nearest
    /// first. A patch already within reach (or with no reach, on
    /// the tile underfoot) is spawned whole; the rest within `budget_ms`,
    /// each tree charged [`TREE_AFTER_MS`] for what the frame pays for it
    /// after this stage.
    fn trees(&mut self, budget_ms: Option<f64>, ctx: &mut StageCtx) {
        let start = web_time::Instant::now();
        let eye = ctx.camera.position;
        let scale = ctx
            .renderer
            .as_deref()
            .map_or(1.0, |r| r.lod_settings().draw_distance_scale);
        let mut wanted = Vec::new();
        for (i, tile) in self.tiles.iter_mut().enumerate() {
            if let State::In { forest, .. } = &mut tile.state {
                let underfoot = tile.footprint.holds(eye.x, eye.z);
                forest.weigh(
                    i,
                    (eye.x, eye.z),
                    scale,
                    underfoot,
                    &self.holds,
                    &mut self.leaving,
                    &mut wanted,
                );
            }
        }
        if wanted.is_empty() {
            return;
        }
        flint_core::scope!("terrain::stream::trees");
        wanted.sort_by(Wanted::order);
        let mut spawned = 0;
        for w in wanted {
            let tile = &mut self.tiles[w.tile];
            let State::In { forest, .. } = &mut tile.state else {
                continue;
            };
            let budget = if w.late { None } else { budget_ms };
            loop {
                let batch = tree_batch(forest.left(w.patch), budget, elapsed_ms(&start), spawned);
                if batch == 0 {
                    break;
                }
                spawned += forest.spawn(
                    w.patch,
                    batch,
                    ctx.world,
                    tile.entity,
                    &tile.name,
                    &mut self.leaving,
                );
            }
            if forest.left(w.patch) > 0 {
                // The frame is full
                return;
            }
        }
    }

    /// Tile `i` goes: out of the renderer, off the ground, its trees to
    /// despawn. Whether the ground moved.
    fn leave(&mut self, i: usize, ctx: &mut StageCtx) -> bool {
        flint_core::scope!("terrain::stream::leave");
        let moved = self.take_out(i, ctx);
        if moved {
            tracing::info!("Terrain '{}' streamed out", self.tiles[i].name);
        }
        moved
    }

    /// Whatever of tile `i` is in taken out, its state `Out`. Whether the
    /// ground moved.
    fn take_out(&mut self, i: usize, ctx: &mut StageCtx) -> bool {
        let tile = &mut self.tiles[i];
        let state = std::mem::replace(&mut tile.state, State::Out);
        let trees = match state {
            State::Out | State::Wanted | State::Failed => return false,
            // A thread's work runs on and is dropped
            State::Baking(_) => return false,
            State::Arriving(arrival) => {
                self.retire.send(arrival);
                Vec::new()
            }
            State::In { mut forest, rock } => {
                let trees = forest.take_ids();
                self.retire.send(forest);
                // Its rock's pieces go with it at once (#2279), so a tile
                // back before a slow despawn finished finds their names
                // free; their bodies are named for physics below
                let gone: Vec<EntityId> = rock
                    .into_iter()
                    .flat_map(|id| ctx.world.despawn(id).unwrap_or_default())
                    .collect();
                ctx.resources
                    .get_or_insert_with(Surfaces::default)
                    .gone
                    .extend(gone);
                trees
            }
        };
        if let Some(feature) = ctx
            .renderer
            .as_deref_mut()
            .and_then(|r| r.feature_mut::<TerrainFeature>())
        {
            feature.remove(tile.entity);
        }
        let empty = match ctx.resources.get_mut::<SceneGround>() {
            Some(ground) => {
                if let Some(gone) = ground.take(tile.entity) {
                    self.retire.send(Box::new(gone));
                }
                // Its stand-in answers on (#2287), whatever else is in
                ground.is_empty()
            }
            None => false,
        };
        if empty {
            ctx.resources.remove::<SceneGround>();
        }
        let surfaces = ctx.resources.get_or_insert_with(Surfaces::default);
        surfaces.grids.retain(|g| g.entity != tile.entity);
        surfaces.gone.push(tile.entity);
        self.leaving.extend(trees);
        true
    }

    /// The trees of tiles that left despawned, within `budget_ms` (`None`:
    /// all), their bodies named for physics to remove.
    fn despawn(&mut self, budget_ms: Option<f64>, ctx: &mut StageCtx) {
        if self.leaving.is_empty() {
            return;
        }
        flint_core::scope!("terrain::stream::despawn");
        let start = web_time::Instant::now();
        let mut gone = Vec::new();
        let mut taken = 0;
        // A row a frame, and never past the budget: physics removes their
        // bodies on the same frame
        while let Some(id) = self.leaving.pop() {
            gone.extend(ctx.world.despawn(id).unwrap_or_default());
            taken += 1;
            let full =
                taken >= TREES_PER_FRAME || elapsed_ms(&start) >= budget_ms.unwrap_or(f64::MAX);
            if budget_ms.is_some() && full {
                break;
            }
        }
        ctx.resources
            .get_or_insert_with(Surfaces::default)
            .gone
            .extend(gone);
    }
}

/// The pieces of a tile's rock among `children` (its scattered children,
/// named `<name>__...`): by its recipe's `[[rock]]` rules (#2279), so a
/// tree is never taken for one. None without a recipe.
pub(super) fn rock_pieces(
    world: &flint_ecs::FlintWorld,
    name: &str,
    spec: Option<&crate::spec::TerrainSpec>,
    children: &[EntityId],
) -> Vec<EntityId> {
    let Some(spec) = spec.filter(|s| !s.rock.is_empty()) else {
        return Vec::new();
    };
    let prefix = format!("{name}__");
    children
        .iter()
        .copied()
        .filter(|&id| {
            world
                .get_name(id)
                .and_then(|n| n.strip_prefix(&prefix))
                .and_then(|suffix| crate::rock::part_of(&spec.rock, suffix))
                == Some(crate::rock::RockPart::Piece)
        })
        .collect()
}

/// Whether a tile in `state` has its ground in: in, or arriving (its ground
/// came first).
fn ground_in(state: &State) -> bool {
    matches!(state, State::In { .. } | State::Arriving(_))
}

/// The order the wanted tiles go to the worker (#1990), each given as how
/// near it is to the nearest point holding it (`None`: no hold reaches it)
/// and to the camera: the held first, nearest their point, then the rest
/// nearest the camera. Indices into `queue`.
fn bake_order(queue: &[(Option<f32>, f32)]) -> Vec<usize> {
    let key = |k: usize| match queue[k] {
        (Some(held), _) => (0, held),
        (None, eye) => (1, eye),
    };
    let mut order: Vec<usize> = (0..queue.len()).collect();
    order.sort_by(|&a, &b| {
        let (ka, kb) = (key(a), key(b));
        ka.0.cmp(&kb.0).then(ka.1.total_cmp(&kb.1))
    });
    order
}

/// `arrival`'s chunks staged into the renderer within `budget_ms` and
/// committed once all are up. Whether it is drawn now (with no renderer,
/// at once: nothing draws it).
fn upload(
    arrival: &mut Arrival,
    budget_ms: Option<f64>,
    ctx: &mut StageCtx,
    retire: &Retire,
) -> bool {
    flint_core::scope!("terrain::stream::upload");
    let start = web_time::Instant::now();
    let (Some(renderer), Some((device, queue))) = (ctx.renderer.as_deref_mut(), ctx.gpu) else {
        return true;
    };
    let scope = renderer.asset_scope();
    let Some(feature) = renderer.feature_mut::<TerrainFeature>() else {
        return true;
    };
    let bake = &arrival.bake;
    let entity = bake.entity;
    let config = &bake.made.config;
    if !arrival.staged {
        let beside = bake.terrain.range.as_ref().map_or(0, |r| r.neighbours());
        // A window cut from the range's map goes up a slice of rows a frame
        let splat = match crate::scene::splat_arg(&bake.made.splat) {
            TerrainSplat::Pixels { width, height, .. } => TerrainSplat::Reserved { width, height },
            other => other,
        };
        flint_core::scope!("terrain::stream::stage");
        arrival.staged = feature.stage(
            device,
            queue,
            &scope,
            entity,
            &bake.terrain.chunks,
            beside,
            config.lod_distance,
            config.texture_tile,
            config.metallic,
            config.roughness,
            splat,
            &config.layer_textures,
            &config.layer_surfaces,
            &scope.scene_dir,
        );
        if !arrival.staged {
            // No pipelines yet: the next frame
            return false;
        }
    }
    let spent = |start: &web_time::Instant| budget_ms.is_some_and(|b| elapsed_ms(start) >= b);
    let left = |start: &web_time::Instant| budget_ms.map(|b| (b - elapsed_ms(start)).max(0.0));
    if let TerrainSplat::Pixels { rgba, height, .. } = crate::scene::splat_arg(&bake.made.splat) {
        if arrival.next_row < height {
            if spent(&start) {
                return false;
            }
            flint_core::scope!("terrain::stream::splat");
            arrival.next_row =
                feature.stage_splat(queue, entity, rgba, arrival.next_row, left(&start));
            if arrival.next_row < height {
                return false;
            }
        }
    }
    let p = bake.position;
    let transform = Transform {
        position: Vec3::new(p[0], p[1], p[2]),
        ..Default::default()
    };
    let count = bake.terrain.chunks.len();
    if arrival.next_chunk < count && spent(&start) {
        return false;
    }
    flint_core::scope!("terrain::stream::chunks");
    let from = arrival.next_chunk;
    // Each chunk retired once it is up, freed off the frame and slowly
    let bake = &mut arrival.bake;
    arrival.next_chunk = feature.stage_chunks(
        device,
        entity,
        &mut bake.terrain.chunks,
        bake.levels.as_deref_mut(),
        &transform,
        from,
        left(&start),
        &mut |chunk, levels| retire.send(Box::new((chunk, levels))),
    );
    arrival.next_chunk >= count && feature.commit(entity)
}

/// The work of `order` begun where no frame waits on it: a thread, or on
/// the web the frames' slices.
fn start_job(order: TileOrder, shaper: Option<ShapeMaker>) -> Job {
    #[cfg(not(target_arch = "wasm32"))]
    {
        let name = format!("terrain tile {}", order.name);
        let here = order.clone();
        match std::thread::Builder::new()
            .name(name)
            .spawn(move || made(order, shaper))
        {
            Ok(handle) => Job::Thread(handle),
            // No thread to be had: the frames' slices, as on the web
            Err(_) => Job::Slices(Box::new(TileWork::new(here)), shaper),
        }
    }
    #[cfg(target_arch = "wasm32")]
    {
        Job::Slices(Box::new(TileWork::new(order)), shaper)
    }
}

/// What a tile no longer needs, freed off the frame and slowly (#1889): a
/// streamed tile's chunks once they are up, the rest of its bake once it
/// is in, the ground of one that left. Freed on the frame, a chunk's few
/// blocks now and then cost 2 ms, and a whole bake at once (on any thread)
/// 16-20 ms: Windows hands a free block back to the system, which stalls
/// every thread. A thread of its own frees one thing a millisecond. On the
/// web, where threads aren't assumed, `send` frees at once.
pub(super) struct Retire {
    #[cfg(not(target_arch = "wasm32"))]
    to: Option<std::sync::mpsc::Sender<Box<dyn Send>>>,
}

impl Retire {
    fn new() -> Self {
        #[cfg(not(target_arch = "wasm32"))]
        {
            let (to, from) = std::sync::mpsc::channel::<Box<dyn Send>>();
            let started = std::thread::Builder::new()
                .name("terrain retire".into())
                .spawn(move || {
                    // Ends when the streamer (and its sender) goes
                    while let Ok(what) = from.recv() {
                        drop(what);
                        std::thread::sleep(std::time::Duration::from_millis(1));
                    }
                })
                .is_ok();
            Self {
                to: started.then_some(to),
            }
        }
        #[cfg(target_arch = "wasm32")]
        Self {}
    }

    /// `what` to be freed: off the frame, or here when there is no thread.
    fn send(&self, what: Box<dyn Send>) {
        #[cfg(not(target_arch = "wasm32"))]
        if let Some(to) = &self.to {
            // A closed channel hands it back, freed here
            let _ = to.send(what);
            return;
        }
        drop(what);
    }
}

/// How many trees to spawn next, of `left`, within `budget_ms` (`None`:
/// every one) with `spent_ms` of it gone and `spawned` trees already
/// spawned this frame, each owing [`TREE_AFTER_MS`]. 0: the frame is
/// full. The frame's first batch always goes, so a tile comes in.
fn tree_batch(left: usize, budget_ms: Option<f64>, spent_ms: f64, spawned: usize) -> usize {
    let Some(budget) = budget_ms else {
        return left;
    };
    let batch = TREE_BATCH.min(left);
    let owed = (spawned + batch) as f64 * TREE_AFTER_MS;
    if spawned > 0 && spent_ms + owed > budget {
        return 0;
    }
    batch
}

fn elapsed_ms(start: &web_time::Instant) -> f64 {
    start.elapsed().as_secs_f64() * 1000.0
}

#[cfg(test)]
mod tree_tests {
    use super::*;

    /// The trees one frame spawns when each takes `each_ms` to spawn.
    fn a_frame(left: usize, budget: Option<f64>, each_ms: f64) -> usize {
        let mut spawned = 0;
        loop {
            let batch = tree_batch(left - spawned, budget, spawned as f64 * each_ms, spawned);
            if batch == 0 {
                return spawned;
            }
            spawned += batch;
        }
    }

    #[test]
    fn a_frame_spawns_the_trees_whose_cost_after_it_fits_the_budget() {
        // Spawning a tree takes about 6 us on the bench: a dozen a frame
        let n = a_frame(1000, Some(FRAME_BUDGET_MS), 0.006);
        assert_eq!(n, 12);
        assert!(n as f64 * (TREE_AFTER_MS + 0.006) <= FRAME_BUDGET_MS);
        // Spawning free, the charge alone holds it
        assert_eq!(a_frame(1000, Some(FRAME_BUDGET_MS), 0.0), 16);
    }

    #[test]
    fn held_tiles_go_to_the_worker_first_nearest_their_point() {
        // Two near the camera, two held (one far off, one nearer its point)
        let queue = [
            (None, 50.0),
            (Some(300.0), 900.0),
            (None, 10.0),
            (Some(0.0), 1200.0),
        ];
        assert_eq!(bake_order(&queue), [3, 1, 2, 0]);
        // With no holds, the camera's order as before
        assert_eq!(bake_order(&[(None, 3.0), (None, 1.0)]), [1, 0]);
        assert!(bake_order(&[]).is_empty());
    }

    #[test]
    fn a_frame_with_no_budget_spawns_every_tree_and_a_spent_one_still_spawns_a_batch() {
        assert_eq!(a_frame(1000, None, 0.006), 1000);
        assert_eq!(a_frame(1000, Some(0.01), 0.0), TREE_BATCH);
        assert_eq!(a_frame(3, Some(FRAME_BUDGET_MS), 0.0), 3);
        assert_eq!(a_frame(0, Some(FRAME_BUDGET_MS), 0.0), 0);
    }
}
