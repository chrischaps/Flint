//! The walker pushes what it walks into (#1766): a dynamic body the
//! controller's sweep met this step is given the walker's speed along the
//! contact, at no more than `push_force` newtons. Static and kinematic
//! bodies stay walls.
//!
//! Rapier has `solve_character_collision_impulses` for this, but in 0.22
//! it clears its contacts for each dynamic body it finds near the
//! character, so of two crates side by side (or a row of dominoes) only
//! the last it found is pushed. This is the same idea, one contact per
//! body the sweep met, and a cap on the force, so a heavy body gives way
//! slowly and a light one at once.

use flint_physics::rapier::control::CharacterCollision;
use flint_physics::rapier::parry::query;
use flint_physics::rapier::prelude::*;
use flint_physics::PhysicsSystem;

/// How near the walker's capsule a body's surface counts as touching it,
/// in metres: the controller keeps 0.01 between them, and a little more
/// lets a body the sweep met but the step moved away still be found.
const TOUCH: Real = 0.05;

/// One body to push: where, and how hard.
#[derive(Debug, Clone, Copy)]
pub(crate) struct Push {
    collider: ColliderHandle,
    body: RigidBodyHandle,
    impulse: Vector<Real>,
    at: Point<Real>,
}

/// Push the dynamic bodies among `collisions` (the colliders the walker's
/// sweep met this step). `at` is the walker's pose after its move, and
/// `velocity` what it meant to move at, in metres a second. Each body's
/// speed along the contact normal is brought up to the walker's, with an
/// impulse no larger than `force * dt`. `scratch` is reused step to step.
#[allow(clippy::too_many_arguments)]
pub(crate) fn push_bodies(
    physics: &mut PhysicsSystem,
    collisions: &[CharacterCollision],
    shape: &dyn Shape,
    at: &Isometry<Real>,
    velocity: Vector<Real>,
    force: Real,
    dt: Real,
    scratch: &mut Vec<Push>,
) {
    scratch.clear();
    if force <= 0.0 || dt <= 0.0 || collisions.is_empty() {
        return;
    }
    let most = force * dt;
    for collision in collisions {
        if scratch.iter().any(|p| p.collider == collision.handle) {
            continue;
        }
        let Some(collider) = physics.colliders().get(collision.handle) else {
            continue;
        };
        let Some(body_handle) = collider.parent() else {
            continue;
        };
        let Some(body) = physics.bodies().get(body_handle) else {
            continue;
        };
        if !body.is_dynamic() {
            continue;
        }
        let Ok(Some(contact)) =
            query::contact(at, shape, collider.position(), collider.shape(), TOUCH)
        else {
            continue;
        };
        // Out of the walker, into the body
        let normal = *contact.normal1;
        let closing = velocity.dot(&normal) - body.velocity_at_point(&contact.point2).dot(&normal);
        if closing <= 0.0 {
            continue;
        }
        let impulse = (closing * body.mass()).min(most);
        if impulse <= 0.0 {
            continue;
        }
        scratch.push(Push {
            collider: collision.handle,
            body: body_handle,
            impulse: normal * impulse,
            at: contact.point2,
        });
    }
    let bodies = physics.bodies_mut();
    for push in scratch.iter() {
        if let Some(body) = bodies.get_mut(push.body) {
            body.apply_impulse_at_point(push.impulse, push.at, true);
        }
    }
}
