//! A skinned model's joints turned by hand from the world (#2362): the one
//! file that spells `skeleton.joint_rotations`.
//!
//! A script's `set_joint_rotation(id, joint, x, y, z)` writes a joint's turn
//! here, Euler degrees in the joint's own frame keyed by its glTF name, and
//! `clear_joint_rotation` takes it out. The skeletal kind follows the table
//! every frame into [`crate::skeletal_sync::SkeletalSync::follow_joint_turns`],
//! which lays each turn on top of the clips and layers, as the previewer's
//! `--pose-bone` does. Written to the entity, the turn holds in the player and
//! in `flint render --scripts --anim-time` alike, and a scene may author one.

use flint_core::components as comp;
use flint_core::toml_util::toml_vec3;
use flint_core::EntityId;
use flint_ecs::{ComponentsMut, FlintWorld};

/// The `skeleton` field the turns are in: a table of joint name to `[x, y,
/// z]` degrees.
pub const JOINT_ROTATIONS: &str = "joint_rotations";

/// One joint's turn as the world holds it: its name and Euler degrees
/// (pitch x, yaw y, roll z, the order `transform.rotation` turns in).
pub type JointTurn = (String, [f32; 3]);

/// The joints the entity's `skeleton` turns, in name order; empty when none.
/// A value that is no three numbers is left out.
pub fn read(world: &FlintWorld, entity: EntityId) -> Vec<JointTurn> {
    let view = world.view(entity, comp::SKELETON);
    let Some(table) = view.raw(JOINT_ROTATIONS).and_then(|t| t.as_table()) else {
        return Vec::new();
    };
    let mut turns: Vec<JointTurn> = table
        .iter()
        .filter_map(|(joint, angles)| Some((joint.clone(), toml_vec3(angles)?)))
        .collect();
    turns.sort_by(|a, b| a.0.cmp(&b.0));
    turns
}

/// Turn `joint` by `angles` (degrees), replacing a turn it had.
pub fn set(comps: &mut ComponentsMut<'_>, joint: &str, angles: [f32; 3]) {
    let mut table = current(comps);
    let angles = angles
        .iter()
        .map(|&a| toml::Value::Float(f64::from(a)))
        .collect();
    table.insert(joint.to_string(), toml::Value::Array(angles));
    comps.set_field(comp::SKELETON, JOINT_ROTATIONS, toml::Value::Table(table));
}

/// Give `joint` back to the clips. A joint with no turn is left as it is.
pub fn clear(comps: &mut ComponentsMut<'_>, joint: &str) {
    let mut table = current(comps);
    if table.remove(joint).is_some() {
        comps.set_field(comp::SKELETON, JOINT_ROTATIONS, toml::Value::Table(table));
    }
}

/// The table as it stands, empty when there is none.
fn current(comps: &mut ComponentsMut<'_>) -> toml::Table {
    comps
        .get_mut(comp::SKELETON)
        .and_then(|s| s.get(JOINT_ROTATIONS))
        .and_then(|t| t.as_table())
        .cloned()
        .unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_turn_is_written_read_and_cleared() {
        let mut world = FlintWorld::new();
        let id = world.spawn("skier").unwrap();
        {
            let mut comps = world.get_components_mut(id).unwrap();
            set(&mut comps, "mixamorig:Spine", [0.0, 40.0, 0.0]);
            set(&mut comps, "mixamorig:Head", [10.0, 0.0, 0.0]);
            set(&mut comps, "mixamorig:Spine", [0.0, 30.0, 0.0]);
        }
        assert_eq!(
            read(&world, id),
            vec![
                ("mixamorig:Head".to_string(), [10.0, 0.0, 0.0]),
                ("mixamorig:Spine".to_string(), [0.0, 30.0, 0.0]),
            ]
        );
        {
            let mut comps = world.get_components_mut(id).unwrap();
            clear(&mut comps, "mixamorig:Head");
            clear(&mut comps, "mixamorig:Nowhere");
        }
        assert_eq!(
            read(&world, id),
            vec![("mixamorig:Spine".to_string(), [0.0, 30.0, 0.0])]
        );
    }

    #[test]
    fn an_entity_with_no_skeleton_turns_nothing() {
        let mut world = FlintWorld::new();
        let id = world.spawn("crate").unwrap();
        assert!(read(&world, id).is_empty());
    }
}
