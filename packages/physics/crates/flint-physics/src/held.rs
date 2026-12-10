//! Bodies held still over ground that isn't in (#1975).
//!
//! A streamed range (the terrain package's, #1889) has ground only where
//! its tiles are in: a tile the camera leaves behind takes its heightfield
//! with it, and a body resting there would fall through the world for
//! good. So each step, after the sync-in, every dynamic body whose centre
//! is over a tile that is out (the kernel's `GroundGaps`, which the
//! streamer keeps in the run's resources and the player part reads) is taken out of the simulation (Rapier's disabled
//! body: no contacts, no gravity, its pose and velocity kept), and given
//! back the step its ground is in again. One asleep when it was held
//! sleeps on, so it is where it was to the bit; one moving moves on.
//!
//! Nothing moves where the world isn't loaded: a body thrown off the in
//! tiles' edge stops there too, mid-air, until its tile comes. A scene
//! that streams nothing has no gaps, and this is one empty check a step.

use crate::PhysicsSystem;
use flint_core::EntityId;

/// A body held while its ground is out: whether it slept when held, so it
/// sleeps again when let go (taking its ground away woke it).
#[derive(Debug, Clone, Copy)]
pub(crate) struct Held {
    pub(crate) asleep: bool,
}

impl PhysicsSystem {
    /// Holds every dynamic body whose centre is over a gap in the ground
    /// (`gap(x, z)`; `any`: whether there is one at all) still, and lets
    /// go of every held one no longer over any (#1975). Called after the
    /// sync-in, so a body made this step over a gap never falls; in id
    /// order, so a run is the same bytes.
    pub fn hold_over_gaps(&mut self, any: bool, gap: impl Fn(f32, f32) -> bool) {
        if !any && self.held.is_empty() {
            return;
        }
        let bodies = &mut self.physics_world.rigid_body_set;
        let body_map = &self.sync.body_map;

        // Let go of those whose ground is back (or that are gone)
        let mut back = Vec::new();
        for &id in self.held.keys() {
            let over = body_map
                .get(&id)
                .and_then(|h| bodies.get(*h))
                .map(|rb| rb.translation())
                .is_some_and(|t| gap(t.x, t.z));
            if !over {
                back.push(id);
            }
        }
        for id in back {
            let Some(held) = self.held.remove(&id) else {
                continue;
            };
            let Some(rb) = body_map.get(&id).and_then(|h| bodies.get_mut(*h)) else {
                continue;
            };
            rb.set_enabled(true);
            if held.asleep {
                rb.sleep();
            }
        }
        if !any {
            return;
        }

        // Hold those over a gap now
        let mut over: Vec<EntityId> = self
            .sync
            .dynamic_bodies
            .iter()
            .copied()
            .filter(|id| !self.held.contains_key(id))
            .filter(|id| {
                body_map
                    .get(id)
                    .and_then(|h| bodies.get(*h))
                    .is_some_and(|rb| {
                        let t = rb.translation();
                        rb.is_enabled() && rb.is_dynamic() && gap(t.x, t.z)
                    })
            })
            .collect();
        over.sort();
        for id in over {
            let Some(rb) = body_map.get(&id).and_then(|h| bodies.get_mut(*h)) else {
                continue;
            };
            let asleep = rb.is_sleeping();
            rb.set_enabled(false);
            self.held.insert(id, Held { asleep });
        }
    }

    /// The dynamic bodies held still over ground that isn't in (#1975),
    /// by entity.
    pub fn held(&self) -> impl Iterator<Item = EntityId> + '_ {
        self.held.keys().copied()
    }
}
