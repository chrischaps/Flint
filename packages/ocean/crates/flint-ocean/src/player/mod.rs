//! The ocean package's player part (#1741): what a launcher lists
//! ([`PACKAGE`]).
//!
//! | when | what |
//! |---|---|
//! | every renderer a host builds from the package list (the player, `flint render` and its captures, `flint edit`) | [`OceanFeature`](crate::render::OceanFeature), the renderer's ocean |
//! | the scene's build | the [`OceanSubsystem`], which enables the `ocean` module |
//! | `Stage::MadeAssets` | with physics in the build too (the manifest's `[with.physics]`), each `ocean_contact` on a dynamic body takes the solver's velocity (#749) |
//! | before `prepare` | the frame's [`OceanInput`] lent to the feature |
//! | a scene's panels | the F3 Ocean Debug panel ([`panel::for_scene`]), at the kernel's `ScenePanels` point, for a scene with an `ocean` (#1837) |
//!
//! Every scene builds the subsystem, so a script may sample the sea in any
//! scene, as it always could (a flat one without an ocean).

mod module;
pub mod panel;

use crate::OceanInput;
use flint_package::{FrameCtx, Package, Registry, SceneCtx, StageCtx, Subsystem};
use flint_render::FrameInputs;

pub use module::{OceanModule, MODULE, OCEAN_MODULE};

/// The `ocean` package (`packages/ocean/package.toml`).
pub static PACKAGE: OceanPackage = OceanPackage;

pub struct OceanPackage;

impl Package for OceanPackage {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    /// Its render feature (every host's renderer draws the sea through it;
    /// the command line's points copy it from here), its subsystem (every
    /// scene has one), its script module, its line for a project that
    /// leaves it out, and its F3 panel where a debug HUD takes panels.
    fn register(&self, registry: &mut Registry) {
        registry
            .render_feature(crate::render::OceanFeature::make)
            .named_subsystem(crate::PACKAGE_NAME, for_scene)
            .when_left_out(left_out)
            .script_modules(&[&OCEAN_MODULE]);
        if let Some(panels) = registry.point_mut::<flint_package::panels::ScenePanels>() {
            panels.0.push((crate::PACKAGE_NAME, panel::for_scene));
        }
    }
}

/// The scene's subsystem: every scene has one. In a capture it lends no
/// velocities, as physics gave none there.
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    Some(Box::new(OceanSubsystem {
        input: OceanInput::default(),
        capture: ctx.capture.is_some(),
    }))
}

/// What a scene with water hears when the project's `[packages]` leaves
/// `ocean` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    use crate::components as c;
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [
        c::OCEAN,
        c::OCEAN_CONTACT,
        c::WATER_BODY,
        c::WATER_UNDERSIDE,
    ]
    .into_iter()
    .filter(|name| !ctx.world.entities_with_component(name).is_empty())
    .collect();
    flint_package::left_out_line(in_use, crate::PACKAGE_NAME, &uses, "draw no water")
}

/// Enables the `ocean` module and lends the frame's [`OceanInput`].
pub struct OceanSubsystem {
    input: OceanInput,
    capture: bool,
}

impl Subsystem for OceanSubsystem {
    fn name(&self) -> &'static str {
        crate::PACKAGE_NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[MODULE]
    }

    fn update(&mut self, stage: flint_package::Stage, ctx: &mut StageCtx) {
        // A hull on a dynamic body foams with the velocity the solver gave
        // it (#749), where physics' subsystem gathered it before #1741; the
        // renderer differences the rest's motion
        if stage == flint_package::Stage::MadeAssets && !self.capture {
            self.input.contact_velocities.clear();
            #[cfg(feature = "physics")]
            if let Some(physics) = flint_physics::of(ctx.resources) {
                for &id in ctx
                    .world
                    .entities_with_component(crate::components::OCEAN_CONTACT)
                {
                    if let Some(v) = physics.dynamic_velocity(id) {
                        self.input.contact_velocities.push((id, v));
                    }
                }
            }
            #[cfg(not(feature = "physics"))]
            let _ = ctx;
        }
    }

    fn frame_inputs<'s>(&'s self, _ctx: &FrameCtx, inputs: &mut FrameInputs<'s>) {
        inputs.features.give(&self.input);
    }
}
