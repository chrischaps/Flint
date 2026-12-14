//! The cave package: a cave carved out of solid rock by a recipe.
//!
//! A recipe (`*.cave.toml`, [`recipe::Recipe`]) names rooms, the passages
//! between them, the formations that hang and stand in them, and the
//! character of the rock. [`field::Field`] turns it into a signed distance
//! field: negative in the open (air, or water), positive in the rock, zero
//! on the wall. [`nets`] meshes the wall by surface nets, chunk by chunk,
//! and [`bake`] keeps one bake of a recipe for everything that asks: the
//! render feature that draws it, the collider that stands in the physics
//! world, and the scripts that ask how far the nearest wall is.
//!
//! Nothing is stored but the recipe: a cave is made again at each load, in
//! about a second, the same every time from its seed.
//!
//! - [`render`] (the `render` feature): the renderer's cave feature, drawn
//!   through its own rock shader over the core's lights and shadows.
//! - [`player`] (the `player` feature): [`player::PACKAGE`], the subsystem
//!   and the `cave` script module.

pub mod bake;
pub mod field;
pub mod nets;
pub mod noise;
pub mod recipe;

#[cfg(feature = "player")]
pub mod player;
#[cfg(feature = "render")]
pub mod render;

/// The package's name, as `packages/cave/package.toml` declares it.
pub const PACKAGE_NAME: &str = "cave";

/// The component that puts a cave in a scene
/// (`packages/cave/schemas/components/cave.toml`).
pub const CAVE: &str = "cave";
