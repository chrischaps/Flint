//! Two-bone IK on a glTF skin's joints (#2363), beside ADR 0070's chains of
//! entities.
//!
//! A skinned model's joints are not entities, so `ik_two_bone` can't reach
//! them. An `ik_skin` component on the skinned entity names chains of three
//! joints of its skin (`joints = [upper, lower, tip]`: thigh, shin, foot), a
//! `target` and a `pole` entity and a `weight`. Every frame, after the
//! skeletal kind has composed the pose (clips, crossfade, layers, joint
//! offsets), [`SkinIk::run`] turns the upper and lower joints so the tip
//! reaches the target, the middle joint bending toward the pole, and
//! recomputes the bone matrices from the solved pose before they go to the
//! GPU.
//!
//! The solve starts from the composed pose each frame
//! ([`SkeletalSync::composed_pose`]), never from its own last answer, as the
//! entity pass starts from rest, so nothing drifts: the composed pose is
//! left as it was, and only the matrices (bone, global, and so the bone
//! probes) carry the solve. Lengths are the composed pose's, so a clip that
//! stretches a leg is followed. A blend of additive poses is exact after
//! this pass, where a blend of per-pose solves is only near.

use std::collections::HashSet;

use flint_core::{
    mat4_to_quat, quat_conjugate, quat_from_two_vectors, quat_mul, quat_nlerp, quat_normalize,
    solve_two_bone, EntityId, Vec3,
};
use flint_ecs::FlintWorld;

use crate::skeletal_sync::SkeletalSync;
use crate::skeleton::{JointPose, Skeleton};

/// The component's name: chains of a skin's joints held to entities.
pub const IK_SKIN: &str = "ik_skin";

/// Per-scene state: who was solved last pass, and the warnings said.
#[derive(Default)]
pub struct SkinIk {
    /// Entities whose matrices carry a solve: one whose `ik_skin` goes
    /// away gets its composed pose's matrices back.
    solved: HashSet<EntityId>,
    /// `(entity, chain)` already warned about, so a broken chain says so
    /// once, not every frame.
    warned: HashSet<(EntityId, usize)>,
}

/// One chain as the component writes it.
struct Chain {
    joints: [String; 3],
    target: String,
    pole: String,
    weight: f32,
}

impl SkinIk {
    pub fn new() -> Self {
        Self::default()
    }

    /// Forget who was solved and what was said (scene transition).
    pub fn clear(&mut self) {
        self.solved.clear();
        self.warned.clear();
    }

    /// Solve every `ik_skin` chain in `world` on the skeletons `sync`
    /// holds, and recompute each solved skeleton's matrices.
    pub fn run(&mut self, sync: &mut SkeletalSync, world: &FlintWorld) {
        let ids: Vec<EntityId> = world
            .entities_with_component(IK_SKIN)
            .iter()
            .copied()
            .collect();
        let mut now = HashSet::new();
        for id in ids {
            let Some(mut pose) = sync.composed_pose(&id) else {
                self.warn(
                    world,
                    id,
                    0,
                    "the entity has no skeleton (a skinned `model` and a `skeleton`)",
                );
                continue;
            };
            let Some(skeleton) = sync.skeleton_mut(&id) else {
                continue;
            };
            let to_model = world
                .get_world_matrix(id)
                .and_then(|m| flint_core::projection::mat4_inverse_f64(&m));
            let Some(to_model) = to_model else {
                self.warn(world, id, 0, "the entity's transform can't be inverted");
                continue;
            };
            for (i, chain) in read_chains(world, id).into_iter().enumerate() {
                let Some(chain) = chain else {
                    continue;
                };
                if let Err(why) = solve(skeleton, &mut pose, &chain, world, &to_model) {
                    self.warn(world, id, i, &why);
                }
            }
            skeleton.compute_bone_matrices_from(&pose);
            now.insert(id);
        }
        // An entity no longer solved draws its composed pose again
        for id in self.solved.difference(&now) {
            if let Some(pose) = sync.composed_pose(id) {
                if let Some(skeleton) = sync.skeleton_mut(id) {
                    skeleton.compute_bone_matrices_from(&pose);
                }
            }
        }
        self.solved = now;
    }

    fn warn(&mut self, world: &FlintWorld, id: EntityId, chain: usize, why: &str) {
        if self.warned.insert((id, chain)) {
            let name = world.get_name(id).unwrap_or("?");
            log::warn!("ik_skin on {name}, chain {chain}: {why}");
        }
    }
}

/// The entity's chains, in order: `None` for one switched off or at no
/// weight, so the indices in warnings stay the file's.
fn read_chains(world: &FlintWorld, id: EntityId) -> Vec<Option<Chain>> {
    let view = world.view(id, IK_SKIN);
    view.tables("chains")
        .into_iter()
        .map(|c| {
            let weight = c.f32("weight", 1.0).clamp(0.0, 1.0);
            if !c.bool("enabled", true) || weight <= 0.0 {
                return None;
            }
            let names: Vec<String> = c
                .raw("joints")
                .and_then(|v| v.as_array())
                .map(|a| {
                    a.iter()
                        .map(|j| j.as_str().unwrap_or_default().to_string())
                        .collect()
                })
                .unwrap_or_default();
            let joints: [String; 3] = names.try_into().unwrap_or_default();
            Some(Chain {
                joints,
                target: c.str("target", "").to_string(),
                pole: c.str("pole", "").to_string(),
                weight,
            })
        })
        .collect()
}

/// A joint's index by name; the error names the closest joint there is.
fn joint(skeleton: &Skeleton, name: &str) -> Result<usize, String> {
    if name.is_empty() {
        return Err("`joints` must name three joints: [upper, lower, tip]".into());
    }
    skeleton.joint_index(name).ok_or_else(|| {
        let near =
            flint_core::diagnostic::closest(name, skeleton.joint_names.iter().map(String::as_str));
        match near {
            Some(n) => format!("the skin has no joint `{name}` (did you mean `{n}`?)"),
            None => format!("the skin has no joint `{name}`"),
        }
    })
}

/// Whether `joint` is `ancestor` or below it.
fn descends(skeleton: &Skeleton, mut joint: usize, ancestor: usize) -> bool {
    loop {
        if joint == ancestor {
            return true;
        }
        match skeleton.parents.get(joint).copied().flatten() {
            Some(p) => joint = p,
            None => return false,
        }
    }
}

/// A world position in the model's space.
fn into_model(to_model: &[[f64; 4]; 4], p: Vec3) -> Vec3 {
    let (x, y, z) = (p.x as f64, p.y as f64, p.z as f64);
    let c =
        |r: usize| to_model[0][r] * x + to_model[1][r] * y + to_model[2][r] * z + to_model[3][r];
    Vec3::new(c(0) as f32, c(1) as f32, c(2) as f32)
}

fn position(m: &[[f32; 4]; 4]) -> Vec3 {
    Vec3::new(m[3][0], m[3][1], m[3][2])
}

/// `local` turned by `turn`, a rotation in the model's frame about the
/// joint, given the joint's model-space orientation `global`: the parent's
/// frame times `local` is `global`, so `local * global⁻¹ * turn * global`
/// turns the joint by `turn` wherever it hangs (uniform scale assumed, as a
/// skin's joints have).
fn turned(local: [f32; 4], global: [f32; 4], turn: [f32; 4]) -> [f32; 4] {
    let in_joint = quat_mul(&quat_mul(&quat_conjugate(&global), &turn), &global);
    quat_normalize(&quat_mul(&local, &in_joint))
}

/// Solve one chain on `pose`, turning its upper and lower joints. The
/// skeleton's matrices are scratch here: the caller recomputes them.
fn solve(
    skeleton: &mut Skeleton,
    pose: &mut [JointPose],
    chain: &Chain,
    world: &FlintWorld,
    to_model: &[[f64; 4]; 4],
) -> Result<(), String> {
    let upper = joint(skeleton, &chain.joints[0])?;
    let lower = joint(skeleton, &chain.joints[1])?;
    let tip = joint(skeleton, &chain.joints[2])?;
    if upper == lower || !descends(skeleton, lower, upper) {
        return Err(format!(
            "`{}` is not below `{}` in the skin",
            chain.joints[1], chain.joints[0]
        ));
    }
    if tip == lower || !descends(skeleton, tip, lower) {
        return Err(format!(
            "`{}` is not below `{}` in the skin",
            chain.joints[2], chain.joints[1]
        ));
    }
    let place = |key: &str, name: &str| -> Result<Vec3, String> {
        if name.is_empty() {
            return Err(format!("`{key}` is not set"));
        }
        let id = world
            .get_id(name)
            .ok_or_else(|| format!("`{key}` entity {name} not found"))?;
        let p = world
            .get_world_position(id)
            .ok_or_else(|| format!("`{key}` entity {name} has no transform"))?;
        Ok(into_model(to_model, p))
    };
    let target = place("target", &chain.target)?;
    let pole = place("pole", &chain.pole)?;

    skeleton.compute_bone_matrices_from(pose);
    let g = &skeleton.global_matrices;
    let (root, mid, end) = (position(&g[upper]), position(&g[lower]), position(&g[tip]));
    let (a, b) = ((mid - root).length(), (end - mid).length());
    if a < 1e-6 || b < 1e-6 {
        return Err("a bone of the chain has no length in this pose".into());
    }
    let Some(sol) = solve_two_bone(root, target, pole, a, b) else {
        // The pole on the reach line: the bend plane is undefined, so the
        // chain keeps its composed pose this frame
        return Ok(());
    };
    let (upper_was, lower_was) = (pose[upper].rotation, pose[lower].rotation);

    // The upper joint aims the middle one at the solved knee...
    let turn = quat_from_two_vectors((mid - root).to_array(), (sol.mid - root).to_array());
    pose[upper].rotation = turned(upper_was, mat4_to_quat(&g[upper]), turn);
    skeleton.compute_bone_matrices_from(pose);
    // ...and the lower one the tip at the target
    let g = &skeleton.global_matrices;
    let (mid, end) = (position(&g[lower]), position(&g[tip]));
    let turn = quat_from_two_vectors((end - mid).to_array(), (sol.tip - mid).to_array());
    pose[lower].rotation = turned(lower_was, mat4_to_quat(&g[lower]), turn);

    if chain.weight < 1.0 {
        pose[upper].rotation = quat_nlerp(&upper_was, &pose[upper].rotation, chain.weight);
        pose[lower].rotation = quat_nlerp(&lower_was, &pose[lower].rotation, chain.weight);
    }
    Ok(())
}

#[cfg(test)]
mod tests;
