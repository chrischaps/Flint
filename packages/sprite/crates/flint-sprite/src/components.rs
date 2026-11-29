//! The sprite package's component names that no kernel crate reads (#1665).
//! `sprite` and `ui_text` are `flint_core::components::{SPRITE, UI_TEXT}`:
//! the kernel loads the textures and fonts they name with a scene's assets.

/// Where on the screen a 2D sprite or text is pinned, past the camera.
pub const SCREEN_ANCHOR: &str = "screen_anchor";
/// How much of a 2D sprite shows: a bar's fill.
pub const UI_FILL: &str = "ui_fill";
/// How fast a 2D sprite scrolls with the camera, and whether it tiles.
pub const PARALLAX: &str = "parallax";
