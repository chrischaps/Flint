//! The `flight` script module (#2346): what a component can't say. Most of
//! a craft is read and written through its components (`flight_state`,
//! `flight_input`) with `get_field` and `set_field`; these add the steer
//! an AI needs and the velocity as the body has it now.
//!
//! Enabled where a scene has a `flight_controller` (the subsystem runs);
//! elsewhere a call is the "not enabled" error (#698).

use crate::{FLIGHT_CONTROLLER, FLIGHT_INPUT};
use flint_core::EntityId;
use flint_physics::PhysicsSystem;
use flint_script::api::builder::kind::{Array, Entity, Num};
use flint_script::api::Module;
use flint_script::ScriptModule;
use rhai::Dynamic;
use toml::Value;

/// The module's name.
pub const MODULE: &str = "flight";

pub struct FlightModule;

pub static FLIGHT_MODULE: FlightModule = FlightModule;

fn float(v: f64) -> Value {
    Value::Float(v)
}

impl ScriptModule for FlightModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the scene has a flight_controller (the flight package)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "flight_steer_toward",
            "Turn a craft's nose toward a point in the world at its own pitch and yaw rates, for this frame's physics steps: each step works out the stick from where the craft is then and writes it to flight_input.stick (its roll is left as the script set it, and auto_level levels it). Call it every frame the craft should keep steering; a frame without the call flies the stick's pitch and yaw back to the middle. All a simple AI needs, with flight_input.throttle.",
        )
        .arg("id", Entity)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .returns(Num, "degrees between the nose and the point now (0: dead ahead, 180: behind), or -1 for an entity that isn't a craft")
        .run(|call, (id, x, y, z)| {
            let Ok(world) = call.world_mut() else {
                return -1.0;
            };
            if world.get_component(id, FLIGHT_CONTROLLER).is_none() {
                return -1.0;
            }
            let angle = angle_to(world, id, [x as f32, y as f32, z as f32]);
            if world.get_component(id, FLIGHT_INPUT).is_none() {
                let _ = world.set_component(id, FLIGHT_INPUT, Value::Table(Default::default()));
            }
            if let Some(mut c) = world.get_components_mut(id) {
                c.set_field(
                    FLIGHT_INPUT,
                    "steer_toward",
                    Value::Array(vec![float(x), float(y), float(z)]),
                );
                c.set_field(FLIGHT_INPUT, "steering", Value::Boolean(true));
            }
            angle
        });

        m.func(
            "flight_velocity",
            "A craft's velocity, as its body has it now (any dynamic body's, in fact), m/s in the world.",
        )
        .arg("id", Entity)
        .returns(Array, "[x, y, z]; [0, 0, 0] for an entity with no dynamic body")
        .run(|call, (id,)| {
            let v = call
                .resource::<PhysicsSystem>()
                .and_then(|p| p.dynamic_velocity(id))
                .unwrap_or([0.0; 3]);
            v.iter()
                .map(|c| Dynamic::from(*c as f64))
                .collect::<rhai::Array>()
        });
    }
}

/// Degrees between a craft's nose (-Z) and `target`, from its world pose.
fn angle_to(world: &flint_ecs::FlintWorld, id: EntityId, target: [f32; 3]) -> f64 {
    let Some(m) = world.get_world_matrix(id) else {
        return -1.0;
    };
    let nose = [-m[2][0], -m[2][1], -m[2][2]];
    let to = [
        target[0] - m[3][0],
        target[1] - m[3][1],
        target[2] - m[3][2],
    ];
    let dot = |a: [f32; 3], b: [f32; 3]| a[0] * b[0] + a[1] * b[1] + a[2] * b[2];
    let (n, t) = (dot(nose, nose).sqrt(), dot(to, to).sqrt());
    if n < 1e-6 || t < 1e-6 {
        return 0.0;
    }
    ((dot(nose, to) / (n * t)).clamp(-1.0, 1.0) as f64)
        .acos()
        .to_degrees()
}
