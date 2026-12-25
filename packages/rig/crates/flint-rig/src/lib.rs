//! The rig package (ADR 0139, #1621): what a clip drives when it drives a
//! pose of named parts, on the animation package's clock.
//!
//! - **Skeletons** from glTF skins ([`skeleton`]) and their clips
//!   ([`skeletal_clip`]): joint tracks, which node clips share, on the
//!   animation core's one keyframe track (#1664)
//! - **Clips fitted** to the body that plays them ([`fit`], #2440)
//! - **Layers and crossfades** composed joint by joint ([`blend`],
//!   [`skeletal_sync`])
//! - **Node clips** on a model's named child nodes ([`node_clip`],
//!   [`node_sync`])
//! - **Two-bone IK** on chains of entities ([`ik_pass`], ADR 0070) and on a
//!   skin's joints ([`ik_skin`], #2363), and bone probes
//! - **The clip kinds** ([`kind`]): [`SkeletalKind`] and [`NodeKind`] on
//!   `flint_animation`'s seam, and [`Rig`], the rig's calls on an
//!   `AnimationSystem`
//!
//! Its `player` feature is the package's player part (`player::PACKAGE`):
//! both kinds on animation's `ClipKinds` point, a spawned model's skeleton,
//! and the still's IK. Its `cli` feature is the model previewer, `flint
//! edit <model>.glb` (`cli::extensions()`). Its `render` feature is GPU
//! skinning (ADR 0141, #1744): [`render::RigFeature`], the skinned
//! pipelines, each entity's bones and the skinned draws, on the renderer's
//! render-feature seam, which the player part registers; flint-render keeps
//! only the skinned vertex stage and the bone layout every pass redraws
//! through.

pub mod blend;
pub mod bones;
#[cfg(test)]
mod clip_rules_tests;
pub mod fit;
pub mod ik_pass;
pub mod ik_skin;
pub mod joint_turns;
pub mod kind;
pub mod node_clip;
pub mod node_sync;
pub mod skeletal_clip;
pub mod skeletal_sync;
pub mod skeleton;

#[cfg(feature = "player")]
pub mod player;

#[cfg(feature = "render")]
pub mod render;

#[cfg(feature = "cli")]
pub mod cli;

pub use ik_pass::IkPass;
pub use ik_skin::{SkinIk, IK_SKIN};
pub use kind::{publish_bone_probes, NodeKind, Rig, SkeletalKind};
pub use skeletal_sync::{LayerContribution, WRITER_BASE, WRITER_REST};

/// The package's name, as its manifest gives it.
pub const PACKAGE_NAME: &str = "rig";
