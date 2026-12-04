//! The grass package (#1742, epic #1734's Phase 4a; ADR 0089, 0092, 0142):
//! compute grass, tufts of blades scattered for each camera over a ground,
//! culled to its view and drawn indirect, thinned by distance, bent where
//! the player stands, swaying in the wind or on the wooze field's clock.
//! flint-render drew it until this move; now a game with `grass = false`
//! links none of it, and the renderer names none of it.
//!
//! | feature | what |
//! |---|---|
//! | none | the package's name and its settings, [`config::GrassConfig`] (#1863: flint-geometry's until then): plain data, the keys and presets every reader walks |
//! | `render` | [`render::GrassFeature`]: the compute and draw pipelines, both shaders, the ground it grows on (a `grass_ground`'s mask, a terrain's splat map), its input and its capture section |
//! | `player` | [`player::PACKAGE`]: the feature for every host, the subsystem (benders, a terrain's live grass), the F3 panel |
//! | `terrain` | the `[with.terrain]` part: a terrain's grass, grown on the ground its binder made ([`terrain`]) |
//! | `living` | the `[with.living]` part: woozy grass's sway and comb from living's beat ([`living`]) |

#![cfg_attr(test, allow(clippy::disallowed_methods))]

/// The package's name (`packages/grass/package.toml`).
pub const PACKAGE_NAME: &str = "grass";

/// The component of another package that grass reads (#1680): its own,
/// `grass_ground`, is still flint-core's.
pub mod components {
    /// The terrain package's component, which this package's part extends
    /// with its `grass.*` fields (`schemas/with/terrain/`). Spelled here
    /// since the F3 panel and the key list are in a build without terrain.
    pub const TERRAIN: &str = "terrain";
}

pub mod config;
pub use config::GrassConfig;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "player")]
pub mod player;

#[cfg(feature = "terrain")]
pub mod terrain;

#[cfg(feature = "living")]
pub mod living;
