//! The flight package's player part: what a launcher lists ([`PACKAGE`]).
//! Its subsystem flies every `flight_controller` in a scene, and its script
//! module is registered with it.
//!
//! The frame, as the vehicle package lays out its own:
//!
//! | when | what |
//! |---|---|
//! | `scene_loaded` | one [`model::Craft`] per `flight_controller`, its bank child found by name |
//! | `Stage::PreScripts` | `flight_state` from the last step; a player's stick, throttle, strafe and boost from the actions and the mouse |
//! | the builder (`for_scene`) | the craft with a `flight_camera` is the kernel's player (`PlayerView`) |
//! | `fixed_update`, each step | the camera's step for the step before, if this frame ran one; the tuning and `flight_input` read (a steer worked out at this step's pose), the body's velocity and spin set |
//! | `Stage::View` | the camera's step for the frame's last step, then the eye between steps (`PlayerView::eye`); its modifiers back to neutral |
//! | `Stage::Physics` | the bank child's roll between steps; the frame's steer let go |

pub mod camera;
pub mod model;
mod module;
mod subsystem;

use crate::{FLIGHT_CAMERA, FLIGHT_CONTROLLER, FLIGHT_INPUT, FLIGHT_STATE, PACKAGE_NAME};
use flint_package::{Package, Registry, SceneCtx};

pub use subsystem::{Flight, ACTIONS};

/// The `flight` package (`packages/flight/package.toml`).
pub static PACKAGE: FlightPackage = FlightPackage;

pub struct FlightPackage;

impl Package for FlightPackage {
    fn name(&self) -> &'static str {
        PACKAGE_NAME
    }

    /// Its builder, its line for a project that leaves it out, and its
    /// script module.
    fn register(&self, registry: &mut Registry) {
        registry
            .named_subsystem(subsystem::NAME, subsystem::for_scene)
            .when_left_out(left_out)
            .script_modules(&[&module::FLIGHT_MODULE]);
    }
}

/// What a scene with craft hears when the project's `[packages]` leaves
/// `flight` out.
fn left_out(ctx: &SceneCtx) -> Option<String> {
    let in_use = ctx.packages?;
    let uses: Vec<&str> = [FLIGHT_CONTROLLER, FLIGHT_INPUT, FLIGHT_STATE, FLIGHT_CAMERA]
        .into_iter()
        .filter(|c| !ctx.world.entities_with_component(c).is_empty())
        .collect();
    flint_package::left_out_line(in_use, PACKAGE_NAME, &uses, "sit unflown")
}

#[cfg(test)]
mod tests;
