//! What a script asks of a body's motion (#1761): an impulse, a turning
//! impulse, a velocity or a spin. Each waits in [`Pushes`] for the next
//! step's sync-in, after the step's new bodies are made, so a ball spawned
//! and thrown in one `on_update` flies from the step its body is made in.
//! Applied in the order asked: a `set_velocity` then an `apply_impulse`
//! adds the impulse to the velocity set.
//!
//! Units are world space and SI: newton-seconds, newton-metre-seconds,
//! metres a second and radians a second (the script module converts a
//! spin from degrees).

use crate::world::PhysicsWorld;
use flint_core::EntityId;
use rapier3d::prelude::*;
use std::collections::{HashMap, HashSet};

/// One push, in world space and SI units.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Push {
    /// A change of momentum, N·s, through the centre of mass
    Impulse([f32; 3]),
    /// A change of angular momentum, N·m·s
    TorqueImpulse([f32; 3]),
    /// The body's velocity from now, m/s
    Velocity([f32; 3]),
    /// Its spin from now, rad/s
    AngularVelocity([f32; 3]),
}

/// The pushes asked since the last step, and the entities already told
/// that a push missed them.
#[derive(Default)]
pub(crate) struct Pushes {
    pending: Vec<(EntityId, Push)>,
    warned: HashSet<EntityId>,
}

impl Pushes {
    pub(crate) fn push(&mut self, entity: EntityId, push: Push) {
        self.pending.push((entity, push));
    }

    pub(crate) fn is_empty(&self) -> bool {
        self.pending.is_empty()
    }

    /// Everything asked, onto the bodies, waking each. An entity with no
    /// body (no `rigidbody`, or despawned since) is warned once and
    /// skipped; a fixed body takes nothing, as Rapier's does.
    pub(crate) fn apply(
        &mut self,
        bodies: &HashMap<EntityId, RigidBodyHandle>,
        world: &mut PhysicsWorld,
    ) {
        for (entity, push) in self.pending.drain(..) {
            let body = bodies
                .get(&entity)
                .and_then(|h| world.get_rigid_body_mut(*h));
            let Some(body) = body else {
                if self.warned.insert(entity) {
                    tracing::warn!(
                        "physics: entity {} has no body to push (a `rigidbody` makes one); its push is skipped",
                        entity.raw()
                    );
                }
                continue;
            };
            let v = |a: [f32; 3]| vector![a[0], a[1], a[2]];
            match push {
                Push::Impulse(j) => body.apply_impulse(v(j), true),
                Push::TorqueImpulse(l) => body.apply_torque_impulse(v(l), true),
                Push::Velocity(u) => body.set_linvel(v(u), true),
                Push::AngularVelocity(w) => body.set_angvel(v(w), true),
            }
        }
    }

    /// A new scene: nothing asked of the old one's bodies carries over.
    pub(crate) fn clear(&mut self) {
        self.pending.clear();
        self.warned.clear();
    }
}
