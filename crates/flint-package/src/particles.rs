//! The kernel's point for a scene's particles (#1622, ADR 0138's table):
//! the particles package fills it, and the hosts that draw particles ask it,
//! so none of them names the package's crate.
//!
//! The simulation and its render half are the package's (#1738): a
//! [`ParticleSource`] steps and packs, and lends the frame's particles to
//! the renderer as its render feature's input ([`ParticleSource::lend`],
//! `FrameInputs::features`), and the feature, which the package registers
//! with the renderer's others, draws them. The player's frame packs the
//! run's system and lends it through [`Particles::of`] /
//! [`Particles::of_mut`] (the system is a run resource the package puts
//! in); `flint render`'s captures step the capture's own through the same
//! two, and the scene viewer and a still make a system of their own with
//! [`Particles::new`]. A host with no point registered draws none.
//!
//! The point is registered twice by the one package: on the player's
//! [`Registry`](crate::Registry) (`insert_point`) and on the command line's
//! [`Points`](crate::cli::Points), where the viewer and `flint render` find
//! it.

use crate::Resources;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_render::feature::FeatureInputs;

/// A scene's particles, as a host that draws them steps them (#1622): the
/// particles package's system, which the player's frame, `flint render`'s
/// captures and the scene viewer reach through [`Particles`], so none of
/// them names the package's crate. The package makes one and is the one
/// implementation.
///
/// Every call is what the host did on the system itself before the package
/// was one, so a frame steps, packs and draws the same.
pub trait ParticleSource: std::any::Any + Send {
    /// The effects the scene at `scene_path` can see (`particles/*.particles.toml`,
    /// through the project's search), then the world's emitters found.
    fn load(
        &mut self,
        project: &flint_core::project::Project,
        scene_path: &str,
        world: &FlintWorld,
    ) -> flint_core::Result<()>;

    /// Every texture the emitters and effects name.
    fn texture_names(&self) -> Vec<String>;

    /// Load every texture its emitters and effects name, each found by the
    /// project's one asset search (`AssetKind::ParticleTextures`, ADR 0114)
    /// from `scene_dir`, into the renderer's particles feature (#1738). A
    /// renderer without the feature loads nothing.
    fn load_textures(
        &self,
        renderer: &mut flint_render::SceneRenderer,
        device: &wgpu::Device,
        queue: &wgpu::Queue,
        project: &flint_core::project::Project,
        scene_dir: &std::path::Path,
    );

    /// Pick up the world's emitters (a component edited, an entity gone)
    /// without moving time on.
    fn sync_from_world(&mut self, world: &FlintWorld);

    /// One step of `dt` seconds: the world's emitters picked up, then every
    /// particle moved on.
    fn step(&mut self, world: &FlintWorld, dt: f32);

    /// `seconds` on from where it stands, in fixed steps of `dt` (the count
    /// rounded, ADR 0068), so a capture at a time is the same run to run.
    fn simulate_to(&mut self, world: &FlintWorld, seconds: f32, dt: f32);

    /// The clock emitters under a `motion_hold` emit on (#873), and the
    /// frame's whole hold rate.
    fn set_motion(&mut self, seconds: f64, whole_hold: Option<f32>);

    /// Pack the alive particles for the frame, sorted from `eye`.
    fn pack(&mut self, eye: Option<[f32; 3]>);

    /// Lend the particles as packed last to the frame's inputs (#1738):
    /// the package's render feature draws what it finds there, and a frame
    /// with none lent draws none.
    fn lend<'a>(&'a self, inputs: &mut FeatureInputs<'a>);

    /// Particles alive.
    fn total_alive(&self) -> usize;

    /// Emitters, across every effect instance.
    fn emitter_count(&self) -> usize;

    /// Effect instances: an entity's emitter or effect, or a detached one.
    fn instance_count(&self) -> usize;

    /// Each entity whose instance plays an effect asset, with the effect's
    /// name (the viewer's F4 offers to edit each).
    fn entity_effects(&self) -> Vec<(EntityId, String)>;

    /// Every instance started again from its beginning.
    fn restart_all(&mut self);

    /// Every instance and particle dropped, for a new scene.
    fn clear(&mut self);

    /// Itself, for the package's own code to read back.
    fn as_any(&self) -> &dyn std::any::Any;

    /// Itself, for the package's own code to change.
    fn as_any_mut(&mut self) -> &mut dyn std::any::Any;
}

/// What the particles package lends a host that draws particles.
pub struct Particles {
    /// A system of the caller's own, empty, on the package's seed.
    pub new: fn() -> Box<dyn ParticleSource>,
    /// The run's system, among the resources.
    pub of: fn(&Resources) -> Option<&dyn ParticleSource>,
    /// The run's system, to step.
    pub of_mut: fn(&mut Resources) -> Option<&mut dyn ParticleSource>,
    /// Whether a capture draws particles (`flint render --time` or
    /// `--particle-time`), so its scripts' particle calls reach the system:
    /// a still that draws none drops them, saying so once.
    pub set_drawn: fn(&mut Resources, bool),
    /// An inline `particle_emitter` table held to the emitter's own reader:
    /// each problem's key, its message, and whether it is a key the reader
    /// doesn't know (`flint check`'s `bad-emitter`).
    pub emitter_problems: fn(&toml::value::Table) -> Vec<EmitterIssue>,
    /// One `*.particles.toml` read as the scene loader reads it: the name
    /// it registers under, or why it doesn't load, in the loader's words
    /// without the file's path (`flint check`'s `bad-effect`, #1724).
    pub effect_load: fn(&std::path::Path) -> Result<String, String>,
}

/// One problem with an inline emitter, as [`Particles::emitter_problems`]
/// says it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EmitterIssue {
    /// The key it is about (`bursts[1]`, `lifetime`); `None` when the
    /// reader couldn't say.
    pub key: Option<String>,
    /// What is wrong, in the reader's words.
    pub message: String,
    /// A key the reader doesn't know: the emitter plays without it.
    pub unknown: bool,
    /// A suggestion, when there is one.
    pub hint: Option<String>,
}
