//! Sprites, the `sprite` package since #1665 (ADR 0141 section 14): a
//! `sprite` drawn as a camera-facing billboard or a flat 2D quad, and the 2D
//! UI that draws through the same pass (`ui_text`, `screen_anchor`,
//! `ui_fill`, `parallax`).
//!
//! | Module | What |
//! |---|---|
//! | [`render`] | [`SpriteFeature`], the renderer's sprite feature: the 2D sprite pipeline and shader, the batches at the scene pass's `Sprites` band, and each entity read in the renderer's walk |
//! | [`layout`] | where a 2D sprite goes: the nine screen anchors, a fill's clip, the components' value lists |
//! | [`components`] | the names of the package's components the kernel doesn't read |
//! | `player` (its `player` feature) | the package a launcher lists: the feature's maker and the `sprite` and `screen_ui` script modules |
//!
//! A billboard is the kernel's draw kind (ADR 0141's `Billboard`, which the
//! style mask, the veils and the selection outline draw): the feature reads
//! the `sprite` and hands the kernel the quad (`EntityCx::billboard`). A
//! renderer with no sprite feature (a build without this package, or a
//! project with `sprite = false`) draws no sprite, billboard or 2D text, and
//! links no sprite pipeline.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod components;
pub mod layout;
#[cfg(feature = "player")]
pub mod player;
pub mod render;

pub use render::SpriteFeature;

/// The package's name (`packages/sprite/package.toml`).
pub const PACKAGE_NAME: &str = flint_core::components::SPRITE;

/// The 2D sprites' place, as the scene pass's debug group, the pass knobs
/// and a frame's description name it: what the renderer called its 2D
/// sprites before #1665.
pub const PASS_LABEL: &str = "2D sprites";
