//! The sprite package's component names (#1665). No kernel crate reads
//! one (#1852): the kernel loads the texture a `sprite` names and the font
//! a `ui_text` names with a scene's assets because their schemas type those
//! fields `asset` (`textures`, `fonts`), not by these names.

/// A 2D sprite: its texture, size, anchor and layer.
pub const SPRITE: &str = "sprite";
/// 2D text: its string, font, size and alignment.
pub const UI_TEXT: &str = "ui_text";

/// Where on the screen a 2D sprite or text is pinned, past the camera.
pub const SCREEN_ANCHOR: &str = "screen_anchor";
/// How much of a 2D sprite shows: a bar's fill.
pub const UI_FILL: &str = "ui_fill";
/// How fast a 2D sprite scrolls with the camera, and whether it tiles.
pub const PARALLAX: &str = "parallax";
