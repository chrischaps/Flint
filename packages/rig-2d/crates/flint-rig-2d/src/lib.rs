//! 2D skeletal animation, the `rig-2d` package (#1625, ADR 0139 section
//! 13): the 2D cases of the one animation model, on the rig package's
//! skeleton.
//!
//! | Module | What |
//! |---|---|
//! | [`clip`] | the `.cutout.toml` clip format: bone tracks from the setup pose, and events, made into the rig's skeletal clips |
//! | [`kind`] | [`kind::CutoutKind`], the clip kind that plays a cutout rig's clips on animation's clock and writes the pose onto its bones |
//! | [`mesh`] | a `sprite_mesh`'s grid and its two-bone weights, on the CPU |
//! | `render` (its `render` feature) | `DeformDraw`, the skinned 2D sprites on the sprite package's 2D-draw point |
//! | `player` (its `player` feature) | the package a launcher lists |
//!
//! A cutout character is a root (`cutout`) over a tree of `bone` entities
//! ([`flint_rig::bones`]); its sprite parts hang from the bones, so the
//! pose the kind writes moves them. A mesh-deform part is a `sprite_mesh`
//! whose grid follows two bones at each joint: it bends where a cutout
//! would crack. Both read the bones' world matrices, so two-bone IK and
//! scripts move them as clips do.

#![cfg_attr(test, allow(clippy::disallowed_methods))]

pub mod clip;
pub mod kind;
pub mod mesh;
#[cfg(feature = "player")]
pub mod player;
#[cfg(feature = "render")]
pub mod render;

/// The package's name (`packages/rig-2d/package.toml`).
pub const PACKAGE_NAME: &str = "rig-2d";

/// A cutout rig's root: `clips`, its `.cutout.toml`.
pub const CUTOUT: &str = "cutout";

/// A sprite skinned to bones.
pub const SPRITE_MESH: &str = "sprite_mesh";
