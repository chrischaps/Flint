//! Geometry above the core (#754): what was `flint_core::ocean`,
//! `flint_core::spline` and `flint_core::ray_mesh`, and the component names
//! of the features built on them.
//!
//! - [`ocean`] - the Gerstner wave spectrum, the one source of the ocean's
//!   surface for its render feature and for scripts' buoyancy (the ocean
//!   package's, which reads its `ocean` component into [`ocean::OceanParams`])
//! - [`spline`] - Catmull-Rom path sampling with twist
//! - [`point_path`] - a Catmull-Rom path through a list of points, read by
//!   distance, with a bank into its turns: a camera's flight (#1158)
//! - [`spline_file`] - a `.spline.toml` read with its mistakes placed by line
//!   and column (#750)
//! - [`sweep`] - a profile polygon swept along a sampled spline: a road, a
//!   wall, a rail, a pipe (#750)
//! - [`scene_sweep`] - a scene's `spline`s sampled and its `spline_mesh`es
//!   swept, with no GPU: what the renderer uploads and what a headless host
//!   stands its colliders on (#1651)
//! - [`ray_mesh`] - rays against the triangles a game draws (ADR 0105)
//! - [`water_body`] - a lake's or a river's mesh (ADR 0094), the plain data
//!   the ocean package draws (#1741)
//! - [`components`] - the `spline` component names
//! - [`terrain_chunk`] - a terrain chunk's mesh, the plain data the terrain
//!   package makes and the renderer draws, so the renderer links no terrain
//!   crate (#1615). The grass settings were here too until #1863: they are
//!   the grass package's (`flint_grass::config`)
//! - [`heightmap`] and [`ground`] - a grid of heights, placed in the world as
//!   a [`ground::GroundField`] scripts pick against (ADR 0095), and the
//!   [`ground::SceneGround`] the terrain package hands its host (#1623)
//! - [`tracks`] - the scene's tracks in the snow (#1987): stamped by a
//!   package's fixed step or a script, kept here on the CPU, drawn by the
//!   terrain package as grooves

pub mod components;
pub mod ground;
pub mod heightmap;
pub mod ocean;
pub mod point_path;
pub mod ray_mesh;
pub mod scene_sweep;
pub mod spline;
pub mod spline_file;
pub mod sweep;
pub mod terrain_chunk;
pub mod tracks;
pub mod triangles;
pub mod water_body;
