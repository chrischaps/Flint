//! Rapier's broad phase, less the pairs that can never touch (#1839).
//!
//! Rapier 0.22's broad phase pairs every two colliders whose boxes
//! overlap, whatever their bodies, and its narrow phase keeps each pair
//! and walks it every step that anything moved (`compute_contacts`'s "TODO:
//! don't iterate on all the edges"), only to clear it again because
//! neither collider's `active_collision_types` lets a fixed body meet a
//! fixed one. A forest of 5,000 static trunks on a terrain is 5,000 such
//! pairs, each trunk with the ground's heightfield, which made Rapier's
//! step 0.3-0.6 ms with nothing moving.
//!
//! [`HoldingBroadPhase`] wraps the default broad phase and holds back a
//! pair the narrow phase would clear on that test, the same test it runs,
//! so the narrow phase never sees it. When either collider of a held pair
//! is modified (its body made dynamic or kinematic, which Rapier marks on
//! every collider of the body, or its collision types changed) and the
//! test passes, the pair is handed over as Rapier would have added it. The
//! inner broad phase is told nothing: it keeps tracking every overlap, so
//! a held pair whose boxes part is dropped when it reports so.

use rapier3d::prelude::*;
use std::collections::HashMap;

/// The default broad phase, holding back pairs that can't touch.
#[derive(Default)]
pub struct HoldingBroadPhase {
    inner: DefaultBroadPhase,
    /// What the inner broad phase said this update
    scratch: Vec<BroadPhasePairEvent>,
    /// Held pairs by each of their colliders, then by the other: both
    /// ways, so a collider's held pairs are found, and one dropped, at once
    held: HashMap<ColliderHandle, HashMap<ColliderHandle, ColliderPair>>,
    /// Hand everything to Rapier's broad phase as it is, holding nothing
    /// and skipping nothing: what a test compares against
    #[cfg(test)]
    pub(crate) plain: bool,
}

/// Whether Rapier's narrow phase would keep a pair between these two
/// colliders, by their bodies' types (`NarrowPhase::compute_contacts` and
/// `compute_intersections`: a pair neither collider's
/// `active_collision_types` passes is cleared). A collider that isn't in
/// the set any more is left to Rapier.
fn can_touch(colliders: &ColliderSet, bodies: &RigidBodySet, pair: &ColliderPair) -> bool {
    let (Some(c1), Some(c2)) = (colliders.get(pair.collider1), colliders.get(pair.collider2))
    else {
        return true;
    };
    let body_type = |c: &Collider| {
        c.parent()
            .and_then(|h| bodies.get(h))
            .map_or(RigidBodyType::Fixed, |b| b.body_type())
    };
    let (t1, t2) = (body_type(c1), body_type(c2));
    c1.active_collision_types().test(t1, t2) || c2.active_collision_types().test(t1, t2)
}

fn order(pair: &ColliderPair) -> (u32, u32, u32, u32) {
    let (a, b) = pair.collider1.into_raw_parts();
    let (c, d) = pair.collider2.into_raw_parts();
    (a, b, c, d)
}

impl HoldingBroadPhase {
    /// How many pairs are held back.
    pub fn held(&self) -> usize {
        self.held.values().map(HashMap::len).sum::<usize>() / 2
    }

    fn hold(&mut self, pair: ColliderPair) {
        let (a, b) = (pair.collider1, pair.collider2);
        self.held.entry(a).or_default().insert(b, pair);
        self.held.entry(b).or_default().insert(a, pair);
    }

    /// Stop holding the pair of `a` and `b`; whether it was held.
    fn release(&mut self, a: ColliderHandle, b: ColliderHandle) -> bool {
        let mut was = false;
        for (x, y) in [(a, b), (b, a)] {
            if let Some(partners) = self.held.get_mut(&x) {
                was |= partners.remove(&y).is_some();
                if partners.is_empty() {
                    self.held.remove(&x);
                }
            }
        }
        was
    }

    /// Forget every held pair of a collider that is gone.
    fn forget(&mut self, gone: ColliderHandle) {
        if let Some(partners) = self.held.remove(&gone) {
            for other in partners.into_keys() {
                if let Some(theirs) = self.held.get_mut(&other) {
                    theirs.remove(&gone);
                    if theirs.is_empty() {
                        self.held.remove(&other);
                    }
                }
            }
        }
    }
}

impl BroadPhase for HoldingBroadPhase {
    fn update(
        &mut self,
        dt: Real,
        prediction_distance: Real,
        colliders: &mut ColliderSet,
        bodies: &RigidBodySet,
        modified_colliders: &[ColliderHandle],
        removed_colliders: &[ColliderHandle],
        events: &mut Vec<BroadPhasePairEvent>,
    ) {
        // Nothing changed, nothing to find. The multi-SAP's update would
        // still walk every region of every layer under a larger one and
        // sort its endpoints again (`SAPLayer::update_regions` marks each
        // region's subregions dirty whether or not the region changed): a
        // forest under a terrain's heightfield re-sorted all its trunks,
        // 80-160 us, twice a step. With no proxy's box moved that sort
        // finds no pair, so the work it leaves pending is done, to the same
        // end, at the next update that has something.
        #[cfg(test)]
        if self.plain {
            self.inner.update(
                dt,
                prediction_distance,
                colliders,
                bodies,
                modified_colliders,
                removed_colliders,
                events,
            );
            return;
        }
        if modified_colliders.is_empty() && removed_colliders.is_empty() {
            return;
        }
        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        self.inner.update(
            dt,
            prediction_distance,
            colliders,
            bodies,
            modified_colliders,
            removed_colliders,
            &mut scratch,
        );
        for &gone in removed_colliders {
            self.forget(gone);
        }
        for event in scratch.drain(..) {
            match event {
                BroadPhasePairEvent::AddPair(pair) => {
                    if can_touch(colliders, bodies, &pair) {
                        // A pair held and now able to touch is handed
                        // over here, by the inner phase's own event
                        self.release(pair.collider1, pair.collider2);
                        events.push(BroadPhasePairEvent::AddPair(pair));
                    } else {
                        self.hold(pair);
                    }
                }
                BroadPhasePairEvent::DeletePair(pair) => {
                    // A held pair is in no narrow phase: nothing to delete
                    if !self.release(pair.collider1, pair.collider2) {
                        events.push(BroadPhasePairEvent::DeletePair(pair));
                    }
                }
            }
        }
        self.scratch = scratch;

        // Held pairs of a changed collider that can touch now, in an order
        // that is the same every run (the held maps' isn't)
        if self.held.is_empty() {
            return;
        }
        let mut freed = Vec::new();
        for handle in modified_colliders {
            let Some(partners) = self.held.get(handle) else {
                continue;
            };
            let start = freed.len();
            freed.extend(
                partners
                    .values()
                    .filter(|pair| can_touch(colliders, bodies, pair))
                    .copied(),
            );
            freed[start..].sort_unstable_by_key(order);
            for pair in &freed[start..] {
                self.release(pair.collider1, pair.collider2);
            }
        }
        events.extend(freed.into_iter().map(BroadPhasePairEvent::AddPair));
    }
}
