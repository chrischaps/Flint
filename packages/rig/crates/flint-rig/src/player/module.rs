//! The `rig` script module (#2362): a skinned model's joints turned from a
//! script. Each call writes the entity's `skeleton.joint_rotations`
//! (`crate::joint_turns`, the one file that spells the key), which the
//! skeletal kind follows next frame onto its joint offsets, on top of the
//! clips and layers (ADR 0116's shape: the script writes the component, the
//! system follows it). Written to the world, a turn holds in the player and
//! in `flint render --scripts --anim-time` alike.

use crate::joint_turns;
use crate::kind::CLIP_SIZE;
use flint_core::components as comp;
use flint_script::api::builder::kind::{Entity, Num, Str};
use flint_script::api::Module;
use flint_script::ScriptModule;

/// The module's name.
pub const MODULE: &str = "rig";

/// The `rig` module, declared by the package and enabled in every scene.
pub struct RigModule;

pub static RIG_MODULE: RigModule = RigModule;

impl ScriptModule for RigModule {
    fn name(&self) -> &'static str {
        MODULE
    }

    fn enabled_when(&self) -> &'static str {
        "the rig package is in the build (every scene)"
    }

    fn declare(&self, m: &mut Module<'_>) {
        m.func(
            "set_joint_rotation",
            "Turn a skinned model's joint, named as its glTF names it, by x, y, z degrees in the joint's own frame, on top of its clips and layers, until cleared.",
        )
        .arg("id", Entity)
        .arg("joint", Str)
        .arg("x", Num)
        .arg("y", Num)
        .arg("z", Num)
        .run(|call, (id, joint, x, y, z)| {
            let world = call.world_mut()?;
            // Written onto an entity with no skeleton the turn would make
            // one, which starts its animator's clip on the skeletal kind
            let skinned = world.get_components(id).map(|c| c.has(comp::SKELETON));
            let unskinned = match skinned {
                Some(true) => {
                    if let Some(mut comps) = world.get_components_mut(id) {
                        joint_turns::set(&mut comps, &joint, [x as f32, y as f32, z as f32]);
                    }
                    None
                }
                Some(false) => Some(world.get_name(id).unwrap_or("?").to_string()),
                None => None,
            };
            match unskinned {
                Some(name) => Err(call.error(format!(
                    "`{name}` has no skeleton: a joint turns on a skinned model with a `skeleton` component"
                ))),
                None => Ok(()),
            }
        });

        m.func(
            "clear_joint_rotation",
            "Give a joint set_joint_rotation turned back to its clips.",
        )
        .arg("id", Entity)
        .arg("joint", Str)
        .run(|call, (id, joint)| {
            if let Some(mut comps) = call.world_mut()?.get_components_mut(id) {
                joint_turns::clear(&mut comps, &joint);
            }
            Ok(())
        });

        m.func(
            "clip_size",
            "How much taller a skinned model stands than the one its playing clip was made for (1 for its own): multiply a walk's ground speed by it and the feet don't slide.",
        )
        .arg("id", Entity)
        .run(|call, (id,)| Ok(call.world()?.view(id, comp::SKELETON).f64(CLIP_SIZE, 1.0)));
    }
}
