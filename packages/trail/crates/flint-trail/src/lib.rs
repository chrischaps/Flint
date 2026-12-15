//! The `trail` package: ribbon trails.
//!
//! An entity with a `trail` component leaves a ribbon behind it as it
//! moves. The ribbon faces the camera, fades from `color` to `color_end`
//! over `lifetime` seconds, and may be kept past that: a path that stays.
//!
//! - [`store`]: the trails themselves, no GPU and no world: points laid by
//!   distance, kept in chunks of one vertex arena, each frame's changes as
//!   a few dirty ranges. Tested on its own.
//! - [`render`]: the render feature (ADR 0141) that draws the store a host
//!   lends it: one vertex buffer, a triangle strip a chunk, a uniform slot
//!   a ribbon.
//! - [`player`]: what flint-player's `trail` feature registers, [`player::PACKAGE`]:
//!   the subsystem that follows every `trail` entity and lends the store to
//!   the frame, and the `trail` script module (`cut_trail`, `clear_trails`,
//!   `trail_points`, `trail_time`, and `set_trail_reveal`, which draws the
//!   ribbons only up to a game time: a fight played back as its threads).

/// The component's name, as `schemas/components/trail.toml` declares it.
pub const TRAIL: &str = "trail";

pub mod store;

#[cfg(feature = "player")]
pub mod player;
#[cfg(feature = "render")]
pub mod render;
