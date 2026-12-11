//! Terrain tiles that stream in and out by distance (#1889).
//!
//! A range's tiles can't all be resident: at 1 m texels a 2048 m tile is
//! about 4.2 M heights, plus its splat, its collider and its forest. A
//! terrain whose component says `load_radius` streams: it is resident while
//! the camera is within that many metres of its footprint ([`Footprint`],
//! the ground it covers in plan) and dropped once the camera is past
//! `unload_radius` (1.25 times the load radius unless written), so a camera
//! along the line between the two doesn't load and drop it every frame
//! ([`Radii::keeps`]).
//!
//! This file is the part with no world, renderer or thread in it: the
//! radii, the footprint, and a tile's work ([`TileWork`]): the recipe baked
//! (or the cache's answer), the tile cut, its chunks made, their levels of
//! detail, its ground, and what its scatter rules place. The player's
//! subsystem (`player/stream.rs`) runs the work on a thread of its own and
//! uploads the result a share a frame; on the web, where threads aren't
//! assumed, it runs [`TileWork::step`] a slice a frame on the main thread;
//! a host that must be the same every run (a capture, a stepped clock) runs
//! it to the end in the frame that asks.

use crate::chunk::{chunk_levels_beside, generate_tile_chunk, ChunkLevels, TerrainChunk};
use crate::components as comp;
use crate::scatter::{ModelAssets, Scattered};
use crate::source::{make_terrain, MadeTerrain};
use crate::Terrain;
use flint_core::project::Project;
use flint_core::EntityId;
use flint_geometry::ground::GroundTile;
use std::path::PathBuf;

/// The unload radius a terrain that writes only its load radius takes, as a
/// share of it: a quarter again, the band a camera can cross back and forth
/// over without a tile coming and going.
pub const UNLOAD_OVER_LOAD: f32 = 1.25;

/// How far from the camera a streamed terrain is kept: loaded within `load`
/// metres of its footprint, dropped past `unload` (never less than `load`).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Radii {
    pub load: f32,
    pub unload: f32,
}

impl Radii {
    /// A `terrain` component's `load_radius` and `unload_radius`. `None`
    /// when it writes no load radius over 0: the terrain is always resident,
    /// as every terrain was before #1889.
    pub fn of(view: &flint_ecs::ComponentView<'_>) -> Option<Self> {
        let load = view.f32("load_radius", 0.0);
        if !(load.is_finite() && load > 0.0) {
            return None;
        }
        let unload = view
            .opt_f32("unload_radius")
            .filter(|r| r.is_finite())
            .unwrap_or(load * UNLOAD_OVER_LOAD)
            .max(load);
        Some(Self { load, unload })
    }

    /// Whether a terrain `distance` metres from the camera stays (when it is
    /// `resident`) or comes in (when it isn't).
    pub fn keeps(&self, resident: bool, distance: f32) -> bool {
        distance <= if resident { self.unload } else { self.load }
    }
}

/// Whether a `terrain` component streams (#1889: its `load_radius`) and is
/// ground, not a far ring.
pub fn streams(view: &flint_ecs::ComponentView<'_>) -> bool {
    Radii::of(view).is_some() && crate::far::FarRing::of(view).is_none()
}

/// A streamed range's props past the load radius (#1979). A tile that isn't
/// in has no entities: what stands on it from the camera is its stand-in
/// and its far trees' cards (#1893), which only a rule with an `impostor`
/// gives. So on a streamed terrain a rule with none takes the default
/// ([`ScatterImpostor::default`](crate::spec::ScatterImpostor): the mesh
/// dithers to a card from 250 m) when a card can be baked of every model it
/// draws ([`bakes_cards`]), and its boulders stand 2 km off as its trees
/// do. Returns the names of the rules it gave one. A terrain that doesn't
/// stream reads its recipe as written.
pub fn default_impostors(
    spec: &mut crate::spec::TerrainSpec,
    recipe: &std::path::Path,
    project: &Project,
    scene_dir: &std::path::Path,
) -> Vec<String> {
    let mut given = Vec::new();
    for rule in &mut spec.scatter {
        if rule.impostor.is_none() && bakes_cards(rule, recipe, project, scene_dir) {
            rule.impostor = Some(Default::default());
            given.push(rule.name.clone());
        }
    }
    given
}

/// Whether a card can be baked of every model `rule` draws (#1892's bake
/// reads a glTF file): each is a `.glb` or `.gltf` the scene's search finds
/// where the spawn looks ([`crate::scatter::model_asset`]). A procgen
/// spec's name has no file, and one not found draws nothing anyway.
pub fn bakes_cards(
    rule: &crate::spec::ScatterRule,
    recipe: &std::path::Path,
    project: &Project,
    scene_dir: &std::path::Path,
) -> bool {
    let choices = rule.choices();
    !choices.is_empty()
        && choices.iter().all(|(name, _)| {
            let asset = crate::scatter::model_asset(name, recipe, scene_dir);
            project
                .resolve(flint_core::project::AssetKind::Models, &asset, scene_dir)
                .is_ok_and(|path| {
                    path.extension().and_then(|e| e.to_str()).is_some_and(|e| {
                        e.eq_ignore_ascii_case("glb") || e.eq_ignore_ascii_case("gltf")
                    })
                })
        })
}

/// The ground a terrain covers in plan: world x and z from its first
/// corner to its last.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Footprint {
    pub min: [f32; 2],
    pub max: [f32; 2],
}

impl Footprint {
    /// Metres in plan from (x, z) to the nearest point of the footprint: 0
    /// on it.
    pub fn distance(&self, x: f32, z: f32) -> f32 {
        let dx = (self.min[0] - x).max(x - self.max[0]).max(0.0);
        let dz = (self.min[1] - z).max(z - self.max[1]).max(0.0);
        (dx * dx + dz * dz).sqrt()
    }

    /// Whether (x, z) is on it, its edges included.
    pub fn holds(&self, x: f32, z: f32) -> bool {
        self.distance(x, z) == 0.0
    }
}

/// What a tile's work is handed: its entity, its component as written, and
/// where the scene's files are. Nothing of the world, so it can go to a
/// thread.
#[derive(Debug, Clone)]
pub struct TileOrder {
    pub entity: EntityId,
    pub name: String,
    /// The `terrain` component's table.
    pub component: toml::Value,
    /// Its entity's transform's position (a tile adds its offset).
    pub position: [f32; 3],
    pub project: Project,
    /// The scene's folder, which the recipe and its files are found from.
    pub scene_dir: PathBuf,
}

/// A tile made, ready to upload: everything [`crate::scene::build_terrain`]
/// makes before the GPU, made where no frame waits on it.
pub struct TileBake {
    pub entity: EntityId,
    pub name: String,
    pub made: MadeTerrain,
    pub terrain: Terrain,
    /// Each chunk's levels and skirts when the terrain draws distance LOD
    /// (#1822), in the chunks' order; `None` without.
    pub levels: Option<Vec<ChunkLevels>>,
    /// Where it stands: the transform, and a tile's offset in its range.
    pub position: [f32; 3],
    /// Its tile of the scene's ground, shared: the ground takes it with no
    /// copy of its heights.
    pub ground: std::sync::Arc<GroundTile>,
    /// What its recipe's scatter rules place on it, and the model each
    /// names, for the host to spawn.
    pub scatter: Option<(Scattered, ModelAssets)>,
    /// How long the work took, start to end (on the web, the slices'
    /// sum).
    pub ms: f64,
}

/// Where a [`TileWork`] is.
enum Step {
    /// The recipe read and baked (or the cache's), and the tile cut.
    Make,
    /// Chunks made, `next` the next (in rows, as the bind makes them).
    Chunks {
        next: u32,
    },
    /// Chunks' levels made, `next` the next.
    Levels {
        next: usize,
    },
    /// Its ground and its scatter.
    Finish,
    Done,
}

/// A tile's work, in steps: run to the end on a thread ([`TileWork::run`])
/// or a slice at a time on the main thread ([`TileWork::step`]). Every
/// step is the bind's own call, in its order, so a streamed tile is the
/// tile the bind makes, to the bit.
pub struct TileWork {
    order: TileOrder,
    step: Step,
    made: Option<MadeTerrain>,
    chunks: Vec<TerrainChunk>,
    grid: (u32, u32),
    resolution: u32,
    levels: Vec<ChunkLevels>,
    ms: f64,
}

impl TileWork {
    pub fn new(order: TileOrder) -> Self {
        Self {
            order,
            step: Step::Make,
            made: None,
            chunks: Vec::new(),
            grid: (1, 1),
            resolution: 2,
            levels: Vec::new(),
            ms: 0.0,
        }
    }

    /// The entity it is for.
    pub fn entity(&self) -> EntityId {
        self.order.entity
    }

    /// The whole work at once: what a thread runs, and a host that must be
    /// the same every run.
    pub fn run(order: TileOrder) -> Result<TileBake, String> {
        let mut work = Self::new(order);
        loop {
            if let Some(done) = work.step(None) {
                return done;
            }
        }
    }

    /// Work until done, or until `budget_ms` has passed (checked after each
    /// chunk and each step; `None`: to the end).
    /// `Some` once it is done, with the tile or why it couldn't be made.
    pub fn step(&mut self, budget_ms: Option<f64>) -> Option<Result<TileBake, String>> {
        let start = web_time::Instant::now();
        let spent = |start: &web_time::Instant| start.elapsed().as_secs_f64() * 1000.0;
        let over = |start: &web_time::Instant| budget_ms.is_some_and(|b| spent(start) >= b);
        let done = loop {
            match self.step {
                Step::Make => match self.make() {
                    Ok(()) => self.step = Step::Chunks { next: 0 },
                    Err(e) => break Some(Err(e)),
                },
                Step::Chunks { next } => {
                    let made = self.made.as_ref().expect("made before its chunks");
                    let range = made.tile.as_ref().map(|t| &t.range);
                    // In the order `Terrain::generate_tile` makes them: row
                    // by row
                    let (col, row) = (next % self.grid.0, next / self.grid.0);
                    self.chunks.push(generate_tile_chunk(
                        &made.heightmap,
                        &made.config,
                        col,
                        row,
                        self.resolution,
                        self.grid.0,
                        self.grid.1,
                        range,
                    ));
                    let count = self.grid.0 * self.grid.1;
                    self.step = if next + 1 < count {
                        Step::Chunks { next: next + 1 }
                    } else if made.config.lod_distance > 0.0 {
                        Step::Levels { next: 0 }
                    } else {
                        Step::Finish
                    };
                }
                Step::Levels { next } => {
                    let beside = self
                        .made
                        .as_ref()
                        .and_then(|m| m.tile.as_ref())
                        .map_or(0, |t| t.range.neighbours());
                    self.levels
                        .push(chunk_levels_beside(&self.chunks[next], self.grid, beside));
                    self.step = if next + 1 < self.chunks.len() {
                        Step::Levels { next: next + 1 }
                    } else {
                        Step::Finish
                    };
                }
                Step::Finish => {
                    self.step = Step::Done;
                    break Some(Ok(self.finish()));
                }
                Step::Done => break Some(Err("the tile's work was already done".into())),
            }
            if over(&start) {
                break None;
            }
        };
        self.ms += spent(&start);
        done.map(|r| {
            r.map(|mut bake| {
                bake.ms = self.ms;
                bake
            })
        })
    }

    /// The recipe baked and the tile cut, as the bind makes it.
    fn make(&mut self) -> Result<(), String> {
        let reports = flint_ecs::ReadReports::new();
        let view = flint_ecs::ComponentView::of(
            &self.order.name,
            comp::TERRAIN,
            Some(&self.order.component),
            &reports,
        );
        let made = make_terrain(&view, &self.order.project, &self.order.scene_dir)?;
        // The grid `Terrain::generate_tile` makes
        let res = made.config.chunk_resolution.max(2);
        let across = |samples: u32| ((samples - 1) as f32 / res as f32).ceil().max(1.0) as u32;
        self.grid = (across(made.heightmap.width), across(made.heightmap.depth));
        self.resolution = res;
        self.chunks = Vec::with_capacity((self.grid.0 * self.grid.1) as usize);
        self.made = Some(made);
        Ok(())
    }

    /// The tile, its ground and its scatter.
    fn finish(&mut self) -> TileBake {
        let made = self.made.take().expect("made before it is finished");
        let terrain = Terrain {
            heightmap: crate::Heightmap::from_raw(
                made.heightmap.clone_heights(),
                made.heightmap.width,
                made.heightmap.depth,
            ),
            chunks_x: self.grid.0,
            chunks_z: self.grid.1,
            chunks: std::mem::take(&mut self.chunks),
            range: made.tile.as_ref().map(|t| t.range.clone()),
        };
        let position = made.position(self.order.position);
        // A splat that doesn't read is the ground's none, as the bind's
        let splat = made
            .splat
            .weights(&self.order.project, &self.order.scene_dir)
            .ok()
            .flatten();
        let ground = std::sync::Arc::new(terrain.ground(
            self.order.entity,
            &self.order.name,
            &made.config,
            position,
            splat,
        ));
        // Its rules test the splat map it is drawn with (SkiMountain#10)
        let drawn = crate::scatter::drawn_splat(
            &made,
            &self.order.project,
            &self.order.scene_dir,
            &self.order.name,
        );
        let scatter =
            crate::scatter::placed(&made, drawn.as_ref().map(Option::as_ref)).map(|scattered| {
                let recipe = made.recipe.as_ref().expect("placed only from a recipe");
                let models = ModelAssets::of(
                    &recipe.source.spec,
                    &recipe.source.path,
                    &self.order.scene_dir,
                );
                (scattered, models)
            });
        let levels = (made.config.lod_distance > 0.0).then(|| std::mem::take(&mut self.levels));
        TileBake {
            entity: self.order.entity,
            name: self.order.name.clone(),
            made,
            terrain,
            levels,
            position,
            ground,
            scatter,
            ms: 0.0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_tile_comes_in_at_the_load_radius_and_goes_past_the_unload() {
        let r = Radii {
            load: 100.0,
            unload: 125.0,
        };
        // Coming in
        assert!(!r.keeps(false, 100.5));
        assert!(r.keeps(false, 100.0));
        // In the band, it stays as it is
        assert!(r.keeps(true, 110.0));
        assert!(!r.keeps(false, 110.0));
        // Going
        assert!(r.keeps(true, 125.0));
        assert!(!r.keeps(true, 125.5));
    }

    #[test]
    fn radii_are_read_from_the_component() {
        let reports = flint_ecs::ReadReports::new();
        let radii = |text: &str| {
            let t: toml::Value = toml::from_str(text).unwrap();
            Radii::of(&flint_ecs::ComponentView::of(
                "t",
                comp::TERRAIN,
                Some(&t),
                &reports,
            ))
        };
        assert_eq!(radii(""), None);
        assert_eq!(radii("load_radius = 0.0"), None);
        assert_eq!(
            radii("load_radius = 800"),
            Some(Radii {
                load: 800.0,
                unload: 1000.0
            })
        );
        assert_eq!(
            radii("load_radius = 800.0\nunload_radius = 900.0"),
            Some(Radii {
                load: 800.0,
                unload: 900.0
            })
        );
        // An unload radius inside the load one is the load one
        assert_eq!(
            radii("load_radius = 800.0\nunload_radius = 100.0"),
            Some(Radii {
                load: 800.0,
                unload: 800.0
            })
        );
    }

    #[test]
    fn the_distance_to_a_footprint_is_to_its_nearest_point() {
        let f = Footprint {
            min: [0.0, 0.0],
            max: [10.0, 20.0],
        };
        assert_eq!(f.distance(5.0, 5.0), 0.0);
        assert!(f.holds(10.0, 20.0));
        assert_eq!(f.distance(13.0, 5.0), 3.0);
        assert_eq!(f.distance(-3.0, 24.0), 5.0);
        assert!(!f.holds(10.1, 0.0));
    }
}
