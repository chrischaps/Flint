//! Comic panels (#880, ADR 0120), the `panels` package since #1739 (ADR
//! 0141 section 13): several cameras and looks in one frame.
//!
//! | Module | What |
//! |---|---|
//! | [`layout`] | the description: a `[panels]` table parsed and edited, each panel's pixel rectangle and camera, and the compositor that lays the pictures on the page |
//! | [`composer`] | [`PanelComposer`], the kernel's view composer (`flint_render::view_composer`): the views the renderer draws, and the page |
//! | `player` (its `player` feature) | the package a launcher lists: the composer's maker, the subsystem and the `panels` script module |
//!
//! The renderer does the drawing: each panel is the whole frame again
//! through `encode_to`, with the panel's `ViewSlot` swapped in. A renderer
//! with no composer (a build without this package) draws every frame as one
//! view, and a scene's `[panels]` is then told once that it is.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod composer;
pub mod layout;
#[cfg(feature = "player")]
pub mod player;

pub use composer::PanelComposer;
pub use layout::{PanelLayout, PanelRect, PanelSpec};

/// The package's name (`packages/panels/package.toml`).
pub const PACKAGE_NAME: &str = "panels";

/// The page's pass, as a described frame and a capture name it.
pub const PAGE_PASS: &str = "Panels";
