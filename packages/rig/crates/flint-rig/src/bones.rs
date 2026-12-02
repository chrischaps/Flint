//! A skeleton whose joints are entities (#1625, ADR 0139 section 13's second
//! gap): a root and the descendants marked `bone`, each joint's rest its
//! entity's transform as the scene wrote it.
//!
//! The skeletal kind's machinery then plays on it as on a glTF skin: clips
//! keyed by joint, crossfades, layers composed joint by joint with masks.
//! What differs is where the pose goes. A glTF skin's pose becomes bone
//! matrices for the GPU; a bone rig's is written back onto its bones'
//! transforms ([`write_pose`]), so whatever hangs from a bone (a cutout's
//! sprite parts, a light, a collider) moves with it, and whatever reads the
//! world after (two-bone IK, a script, a deform mesh's skin) sees the pose.
//!
//! Nothing here is 2D: a rig of boxes on a 3D robot is a bone rig too. The
//! `rig-2d` package builds its cutout characters on it.

use crate::skeleton::{JointPose, Skeleton};
use flint_core::{euler_deg_to_quat, EntityId};
use flint_ecs::FlintWorld;

/// The component that makes an entity a joint of its rig: `name`, the name
/// clips key it by (the entity's own name when not written).
pub const BONE: &str = "bone";

/// A rig's joints, in parent-first order, and the skeleton they make.
#[derive(Clone, Debug)]
pub struct BoneRig {
    /// The entity whose descendants the bones are.
    pub root: EntityId,
    /// Each joint's entity, in the skeleton's joint order.
    pub bones: Vec<EntityId>,
    /// Joint names, hierarchy and rests.
    pub skeleton: Skeleton,
}

impl BoneRig {
    /// The rig under `root`: every descendant with a `bone`, parents before
    /// children (a breadth-first walk), each joint's parent the nearest
    /// ancestor that is a bone (`None` under the root). A non-bone entity
    /// between two bones is part of the lower one's frame (its transform is
    /// the joint's parent offset), as a glTF node between two joints is.
    /// `None` when the root has no bone beneath it.
    pub fn of(world: &FlintWorld, root: EntityId) -> Option<BoneRig> {
        let mut bones: Vec<EntityId> = Vec::new();
        let mut parents: Vec<Option<usize>> = Vec::new();
        let mut offsets: Vec<Option<[[f32; 4]; 4]>> = Vec::new();
        // (entity, nearest bone above it, the frames between that bone and it)
        let mut queue: std::collections::VecDeque<Walked> = world
            .children(root)
            .iter()
            .map(|&c| (c, None, None))
            .collect();
        while let Some((id, above, between)) = queue.pop_front() {
            let is_bone = world
                .get_components(id)
                .is_some_and(|c| c.get(BONE).is_some());
            let (next_above, next_between) = if is_bone {
                parents.push(above);
                offsets.push(between);
                bones.push(id);
                (Some(bones.len() - 1), None)
            } else {
                let own = world
                    .get_transform(id)
                    .map(|t| t.to_matrix())
                    .unwrap_or(IDENTITY);
                let frame = match between {
                    Some(b) => flint_core::mat4_mul(&b, &own),
                    None => own,
                };
                (above, Some(frame))
            };
            for &child in world.children(id) {
                queue.push_back((child, next_above, next_between));
            }
        }
        if bones.is_empty() {
            return None;
        }
        let names = bones.iter().map(|&b| bone_name(world, b)).collect();
        let rests: Vec<JointPose> = bones.iter().map(|&b| rest_of(world, b)).collect();
        Some(BoneRig {
            root,
            skeleton: Skeleton::from_rest(names, parents, offsets, rests),
            bones,
        })
    }

    /// The joint whose name is `name`.
    pub fn joint(&self, name: &str) -> Option<usize> {
        self.skeleton.joint_index(name)
    }
}

/// A bone walk's step: an entity, the nearest bone above it, and the
/// frames between that bone and it.
type Walked = (EntityId, Option<usize>, Option<[[f32; 4]; 4]>);

const IDENTITY: [[f32; 4]; 4] = [
    [1.0, 0.0, 0.0, 0.0],
    [0.0, 1.0, 0.0, 0.0],
    [0.0, 0.0, 1.0, 0.0],
    [0.0, 0.0, 0.0, 1.0],
];

/// The name clips key a bone by: its `bone.name`, else (unwritten or empty)
/// its entity's name.
pub fn bone_name(world: &FlintWorld, bone: EntityId) -> String {
    if let Some(name) = world
        .view(bone, BONE)
        .opt_str("name")
        .filter(|n| !n.is_empty())
    {
        return name.to_string();
    }
    world
        .get_name(bone)
        .map(|n| n.to_string())
        .unwrap_or_default()
}

/// An entity's transform as a joint pose: its position, its rotation (the
/// quaternion when written, else the Euler degrees) and its scale.
pub fn rest_of(world: &FlintWorld, id: EntityId) -> JointPose {
    let Some(t) = world.get_transform(id) else {
        return JointPose::default();
    };
    let rotation = t
        .rotation_quat
        .unwrap_or_else(|| euler_deg_to_quat(t.rotation.x, t.rotation.y, t.rotation.z));
    JointPose {
        translation: t.position.to_array(),
        rotation,
        scale: t.scale.to_array(),
    }
}

/// Write posed joints onto their bones (`poses[i]` onto `bones[i]`, as a
/// [`BoneRig`] orders them; a skeleton's [`Skeleton::posed`]): each bone's
/// `transform` `position`, `rotation_quat` and `scale`.
pub fn write_pose(world: &mut FlintWorld, bones: &[EntityId], poses: &[JointPose]) {
    let floats =
        |v: &[f32]| toml::Value::Array(v.iter().map(|c| toml::Value::Float(*c as f64)).collect());
    for (&bone, pose) in bones.iter().zip(poses) {
        let comp = flint_core::components::TRANSFORM;
        let _ = world.set_field(bone, comp, "position", floats(&pose.translation));
        let _ = world.set_field(bone, comp, "rotation_quat", floats(&pose.rotation));
        let _ = world.set_field(bone, comp, "scale", floats(&pose.scale));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bone(world: &mut FlintWorld, name: &str, parent: Option<EntityId>, x: f32) -> EntityId {
        let id = world.spawn(name).unwrap();
        let mut t = toml::Table::new();
        t.insert(
            "position".into(),
            toml::Value::Array(vec![
                toml::Value::Float(x as f64),
                toml::Value::Float(0.0),
                toml::Value::Float(0.0),
            ]),
        );
        world
            .set_component(id, "transform", toml::Value::Table(t))
            .unwrap();
        world
            .set_component(id, BONE, toml::Value::Table(toml::Table::new()))
            .unwrap();
        if let Some(p) = parent {
            world.set_parent(id, p).unwrap();
        }
        id
    }

    #[test]
    fn a_rig_is_its_bones_parents_first_with_their_rests() {
        let mut world = FlintWorld::new();
        let root = world.spawn("fox").unwrap();
        let hip = bone(&mut world, "hip", Some(root), 0.0);
        // A plain entity between two bones is part of the lower one's frame
        let holder = world.spawn("holder").unwrap();
        world.set_parent(holder, hip).unwrap();
        let shin = bone(&mut world, "shin", Some(holder), 2.0);
        let rig = BoneRig::of(&world, root).unwrap();
        assert_eq!(rig.bones, [hip, shin]);
        assert_eq!(rig.skeleton.joint_names, ["hip", "shin"]);
        assert_eq!(rig.skeleton.parents, [None, Some(0)]);
        assert_eq!(rig.skeleton.rest_poses[1].translation, [2.0, 0.0, 0.0]);
        assert!(rig.skeleton.parent_offsets[1].is_some());
        assert!(BoneRig::of(&world, shin).is_none());
    }

    #[test]
    fn a_written_pose_moves_the_bones_and_what_hangs_from_them() {
        let mut world = FlintWorld::new();
        let root = world.spawn("fox").unwrap();
        let hip = bone(&mut world, "hip", Some(root), 0.0);
        let shin = bone(&mut world, "shin", Some(hip), 2.0);
        let rig = BoneRig::of(&world, root).unwrap();
        // The hip turned a quarter about Z: the shin swings from +X to +Y
        let q = flint_core::quat_from_axis_angle([0.0, 0.0, 1.0], std::f32::consts::FRAC_PI_2);
        let mut posed = rig.skeleton.rest_poses.clone();
        posed[0].rotation = q;
        write_pose(&mut world, &rig.bones, &posed);
        let at = world.get_world_position(shin).unwrap();
        assert!(at.x.abs() < 1e-5 && (at.y - 2.0).abs() < 1e-5, "{at:?}");
    }
}
