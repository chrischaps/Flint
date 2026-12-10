//! What the host built that stands still and can be stood on, as plain
//! data (#1617): the triangles swept along a scene's splines and each
//! terrain's height grid. The kernel builds them with the renderer at a
//! scene's entry and leaves them in the run's resources as [`Surfaces`];
//! the physics package takes them at its build and makes them static
//! colliders. A build without physics leaves them unread.
//!
//! And [`MadeTriangles`]: the triangles of every mesh an asset maker made
//! (a procgen model), by name, kept for the run as the renderer keeps the
//! meshes (#1222), so a collider that names one has its triangles.
//!
//! And [`GroundGaps`]: where a streamed ground isn't in (#1975), so what
//! stands there is held still until it is.

use crate::assets::MadeMeshes;
use flint_core::EntityId;
pub use flint_geometry::triangles::Triangles;
use std::collections::HashMap;
use std::sync::Arc;

/// A fixed mesh's triangles, in the world: a spline's swept road.
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceMesh {
    pub entity: EntityId,
    pub vertices: Vec<[f32; 3]>,
    pub triangles: Vec<[u32; 3]>,
    /// The mesh is a solid, its triangles wound counter-clockwise seen from
    /// outside: it is met from there alone, and nothing sliding over it
    /// catches on the edges between its faces (#1674). A surface with no
    /// inside is met from both sides, and has those bumps.
    pub solid: bool,
    pub friction: f32,
    pub restitution: f32,
}

/// A terrain's heights as a grid where its transform puts it (#1219).
#[derive(Debug, Clone, PartialEq)]
pub struct SurfaceGrid {
    pub entity: EntityId,
    /// Samples along X.
    pub columns: usize,
    /// Samples along Z.
    pub rows: usize,
    /// Row by row: `heights[row * columns + column]`.
    pub heights: Vec<f32>,
    /// The X extent the columns span.
    pub width: f32,
    /// The Z extent the rows span.
    pub depth: f32,
    /// Where column 0, row 0 at height 0 is in the world.
    pub origin: [f32; 3],
    pub friction: f32,
    pub restitution: f32,
    /// Its collider's shape, made already (#1889: a streamed tile's, on its
    /// worker thread, by the [`ShapeMaker`] physics lends): the package
    /// standing things on it takes it instead of making it on the frame.
    /// `None`: it makes it itself.
    pub shape: Option<MadeShape>,
}

/// A grid's collider shape made ahead of the frame (#1889): the physics
/// package's own (its heightfield), held here without being read. Two are
/// equal when they are the one shape.
#[derive(Clone)]
pub struct MadeShape(pub Arc<dyn std::any::Any + Send + Sync>);

impl std::fmt::Debug for MadeShape {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("MadeShape")
    }
}

impl PartialEq for MadeShape {
    fn eq(&self, other: &Self) -> bool {
        Arc::ptr_eq(&self.0, &other.0)
    }
}

/// How a grid's shape is made, lent in the run's resources by the package
/// that makes colliders of grids (physics), so a package that makes a grid
/// off the frame thread (the terrain's streamed tiles, #1889) makes its
/// shape there too: building a heightfield of a million cells was 7 ms of
/// a frame. A plain function, so it goes to any thread.
#[derive(Clone, Copy)]
pub struct ShapeMaker(pub fn(&SurfaceGrid) -> Option<MadeShape>);

impl SurfaceGrid {
    /// The surface of a tile of the ground a scene binder made (the terrain
    /// package's, one a terrain, #1888): its drawn vertex grid where its transform puts it, the
    /// same surface as the chunks' triangles with no seams. The one place
    /// a terrain's friction and bounce are set.
    pub fn of_ground(ground: &flint_geometry::ground::GroundTile) -> Self {
        let grid = &ground.grid;
        Self {
            entity: ground.entity,
            columns: grid.columns,
            rows: grid.rows,
            heights: grid.heights.clone(),
            width: grid.width,
            depth: grid.depth,
            origin: ground.origin,
            friction: 0.8,
            restitution: 0.1,
            shape: None,
        }
    }
}

/// The scene's surfaces, in the order the host built them: the splines'
/// meshes first, then the terrains. Replaced at each scene's entry, and
/// put in again by a package whose ground changed while the scene plays
/// (the terrain package's rebake, #1697): the physics package takes it at
/// its next frame and makes each grid's entity's collider again.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct Surfaces {
    pub meshes: Vec<SurfaceMesh>,
    pub grids: Vec<SurfaceGrid>,
    /// Entities the change despawned (#1825: a rebake's old scatter): the
    /// physics package removes their bodies, since a despawn is unheard.
    /// Empty at a scene's entry.
    pub gone: Vec<EntityId>,
}

/// Where the ground isn't in (#1975): each tile of a streamed range that
/// is out now, as the plan of the world it would stand over. A package
/// whose ground comes and goes (the terrain's streamer, #1889) keeps it in
/// the run's resources, and the package that moves bodies (physics) holds
/// still every dynamic body over a gap until its ground is back, so
/// nothing left behind falls through the world. Absent, or empty: every
/// ground is in.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct GroundGaps {
    pub gaps: Vec<GroundGap>,
}

/// One tile's plan while it is out: world X and Z, its edges included.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct GroundGap {
    /// The terrain whose ground this is.
    pub entity: EntityId,
    /// Least X and Z.
    pub min: [f32; 2],
    /// Most X and Z.
    pub max: [f32; 2],
}

impl GroundGap {
    /// Whether (x, z) is over it, its edges included.
    pub fn holds(&self, x: f32, z: f32) -> bool {
        x >= self.min[0] && x <= self.max[0] && z >= self.min[1] && z <= self.max[1]
    }
}

impl GroundGaps {
    /// Whether (x, z) is over a tile that isn't in.
    pub fn holds(&self, x: f32, z: f32) -> bool {
        self.gaps.iter().any(|g| g.holds(x, z))
    }
}

/// The triangles of the meshes the asset makers made, by name: what the
/// makers write through [`MadeMeshes`], kept in the run's resources.
#[derive(Debug, Default)]
pub struct MadeTriangles {
    made: HashMap<String, Arc<Triangles>>,
    generation: u64,
}

impl MadeTriangles {
    /// The triangles made under `name`, if a maker made a mesh of it.
    pub fn get(&self, name: &str) -> Option<&Arc<Triangles>> {
        self.made.get(name)
    }

    /// Bumped whenever a mesh is made or forgotten: one comparison tells a
    /// reader whether anything changed.
    pub fn generation(&self) -> u64 {
        self.generation
    }
}

impl MadeMeshes for MadeTriangles {
    fn made(&mut self, name: &str, positions: Vec<[f32; 3]>, triangles: Vec<[u32; 3]>) {
        self.made.insert(
            name.to_string(),
            Arc::new(Triangles {
                positions,
                triangles,
            }),
        );
        self.generation += 1;
    }

    fn forget(&mut self, name: &str) {
        if self.made.remove(name).is_some() {
            self.generation += 1;
        }
    }
}
