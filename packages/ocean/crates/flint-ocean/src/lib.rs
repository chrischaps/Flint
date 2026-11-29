//! The ocean package (#1741, ADR 0141): the sea, a game's lakes and rivers
//! (ADR 0094) and the contact foam round what floats (#749), drawn by its
//! own render feature, with the `ocean` script module that samples the
//! same waves.
//!
//! | part | what | Cargo feature |
//! |---|---|---|
//! | [`components`], [`look`], [`OceanInput`] | the component names, the sea's look and tint as plain data, the frame's input | none |
//! | [`render`] | [`OceanFeature`](render::OceanFeature): the pipelines, the shader, the refraction grab and the water bodies on the GPU | `render` |
//! | [`player`] | [`PACKAGE`](player::PACKAGE): the feature registered for every host's renderer, the subsystem that lends the frame's input, the `ocean` module | `player` |
//!
//! The waves themselves are flint-geometry's plain data
//! ([`flint_geometry::ocean`]: the Gerstner spectrum the shader and the
//! scripts both sum), and so is a water body's mesh
//! ([`flint_geometry::water_body`], which `flint_player` re-exports), so a
//! game builds both without linking this crate's renderer.

pub mod components;
pub mod look;
#[cfg(feature = "player")]
pub mod player;
#[cfg(feature = "render")]
pub mod render;

pub use look::{OceanTint, OceanVisuals};

/// The package's name (`packages/ocean/package.toml`): its render feature's
/// and its capture section's.
pub const PACKAGE_NAME: &str = "ocean";

/// What a host lends the ocean's render feature for a frame
/// (`FrameInputs::features`, ADR 0141 section 6): what it knows that the
/// world doesn't say. It was `FrameInputs::contact_velocities` and
/// `ocean_tint` before #1741. Nothing lent: the hulls' motion is their
/// drawn positions differenced, and the sea takes its component's tint (or
/// the deprecated render mode's, which a host lends on its own).
#[derive(Debug, Clone, Default, PartialEq)]
pub struct OceanInput {
    /// A tint for the sea over its `ocean` component's (#746): a replay's,
    /// made from a capture. `None` draws the component's (or the render
    /// mode's).
    pub tint: Option<OceanTint>,
    /// Each `ocean_contact` hull's velocity in m/s this frame, from whoever
    /// knows it (physics, for a dynamic body; #749). A hull not listed has
    /// its drawn position differenced across frames instead.
    pub contact_velocities: Vec<(flint_core::EntityId, [f32; 3])>,
}
