//! Dynamic bodies drawn between fixed steps (#1683).
//!
//! A step writes each dynamic body's pose back to its transform once, so at
//! 144 Hz frames a body moves on about two frames in five. After a frame's
//! steps, each moving body is drawn at its pose blended between the last
//! step's start and its end by the clock's carried fraction
//! (`GameClock::interpolation_alpha`): the standard fixed-step
//! interpolation, at the price of drawing a body up to one step (16.7 ms)
//! behind where it is simulated. The blend goes to the world as a drawn
//! offset ([`FlintWorld::set_drawn_offsets`]), which only what draws reads;
//! scripts, physics and the cameras' own steps keep the stepped poses.
//!
//! **Teleports don't smear.** The start pose is taken right before Rapier's
//! step, after everything that moves a body by hand at that step (a
//! `vehicle_place`, a walker's teleport, a script's push), so a move made
//! between steps is in both poses and only the step's own motion is
//! blended. On the frames before that step a script's move (#1650) is drawn
//! where it was put, with no offset.

use std::collections::HashMap;

use flint_core::EntityId;
use flint_ecs::FlintWorld;
use rapier3d::prelude::*;

use crate::sync::{iso_to_mat4, PhysicsSync};
use crate::world::PhysicsWorld;

/// Each dynamic body's pose as the last step began, and the share of a step
/// the frame was last drawn at.
pub(crate) struct BetweenSteps {
    before: HashMap<EntityId, Isometry<f32>>,
    alpha: f64,
}

impl Default for BetweenSteps {
    fn default() -> Self {
        Self {
            before: HashMap::new(),
            // Before any frame is drawn between steps: at the step's end
            alpha: 1.0,
        }
    }
}

impl BetweenSteps {
    /// The dynamic bodies' poses as Rapier's step begins.
    pub(crate) fn note_step_start(&mut self, sync: &PhysicsSync, physics: &PhysicsWorld) {
        self.before.clear();
        for id in &sync.dynamic_bodies {
            let Some(body) = sync
                .body_map
                .get(id)
                .and_then(|h| physics.get_rigid_body(*h))
            else {
                continue;
            };
            if body.is_dynamic() {
                self.before.insert(*id, *body.position());
            }
        }
    }

    pub(crate) fn forget(&mut self, id: EntityId) {
        self.before.remove(&id);
    }

    pub(crate) fn clear(&mut self) {
        *self = Self::default();
    }

    pub(crate) fn alpha(&self) -> f64 {
        self.alpha
    }

    /// The frame's drawn offsets, at `alpha` of the way through the step
    /// after the last one: for each body that moved in the last step, the
    /// rigid move from where it is (the step's end) back to its blend.
    pub(crate) fn draw(
        &mut self,
        sync: &PhysicsSync,
        physics: &PhysicsWorld,
        world: &mut FlintWorld,
        alpha: f64,
    ) {
        let alpha = if alpha.is_finite() {
            alpha.clamp(0.0, 1.0)
        } else {
            1.0
        };
        self.alpha = alpha;
        let t = alpha as f32;
        let mut offsets = Vec::new();
        for (id, before) in &self.before {
            // A body its package draws between steps itself (`draw_itself`)
            if sync.draw_themselves.contains(id) {
                continue;
            }
            let Some(body) = sync
                .body_map
                .get(id)
                .and_then(|h| physics.get_rigid_body(*h))
            else {
                continue;
            };
            let now = body.position();
            // At rest (or asleep) over the step: drawn where it is, and a
            // renderer keeps its draws
            if before == now || t >= 1.0 {
                continue;
            }
            // Moved by a script since the step (#1650): it stands where it
            // was put, and the offset is from the step's end, about which a
            // spinning body's turn would swing it
            if sync.moved_by_hand(world, *id) {
                continue;
            }
            let Some(drawn) = blend(before, now, t) else {
                continue;
            };
            offsets.push((*id, iso_to_mat4(&(drawn * now.inverse()))));
        }
        // In id order, so the set is the same every run
        offsets.sort_unstable_by_key(|(id, _)| *id);
        world.set_drawn_offsets(offsets);
    }
}

/// `a` to `b` at `t`: the positions lerped, the rotations slerped (the
/// shorter way). `None` only where nalgebra finds no one way between, and
/// then the body is drawn where the step left it.
fn blend(a: &Isometry<f32>, b: &Isometry<f32>, t: f32) -> Option<Isometry<f32>> {
    let rotation = a.rotation.try_slerp(&b.rotation, t, 1e-6)?;
    let translation = a.translation.vector.lerp(&b.translation.vector, t);
    Some(Isometry::from_parts(translation.into(), rotation))
}

#[cfg(test)]
mod tests {
    use super::blend;
    use rapier3d::prelude::*;

    #[test]
    fn a_blend_lerps_the_position_and_slerps_the_turn() {
        let a = Isometry::new(vector![0.0, 0.0, 0.0], vector![0.0, 0.0, 0.0]);
        let b = Isometry::new(vector![2.0, 0.0, 0.0], vector![0.0, 1.0, 0.0]);
        let half = blend(&a, &b, 0.5).unwrap();
        assert!((half.translation.vector.x - 1.0).abs() < 1e-6);
        assert!((half.rotation.angle() - 0.5).abs() < 1e-5);
        // The ends are the ends
        assert_eq!(blend(&a, &b, 1.0).unwrap().translation, b.translation);
        assert_eq!(blend(&a, &b, 0.0).unwrap(), a);
    }
}
