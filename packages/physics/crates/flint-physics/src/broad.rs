//! Rapier's broad phase, less the pairs that can never touch (#1839), with
//! the fixed colliders standing outside its layers (#1962).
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
//! is modified (its body's type changed, which Rapier marks on every
//! collider of the body, or its collision types) and the test passes, the
//! pair is handed over as Rapier would have added it. A held pair whose
//! boxes part is dropped when that is found.
//!
//! **Fixed colliders stand outside the multi-SAP** (#1962). The multi-SAP
//! keeps its proxies in layers by size, each layer's regions five times as
//! wide as the one below, and every update walks the layers from the
//! largest down, marking every subregion of every region dirty whether or
//! not the region changed (`SAPLayer::update_regions`). So every layer
//! under the largest has all its endpoints sorted again, on three axes, at
//! every update that has anything to do: a terrain's heightfield at depth
//! 5 over a forest's trunks at depths 2 and 3 (scaled 0.8 to 1.2, they
//! straddle the two) cost 80-160 us an update, twice a step, as soon as
//! one ball rolled. A collider whose body is fixed when it is first seen
//! is never given to the inner phase: the outside colliders stand in a
//! Parry `Qbvh` of their own, updated in place, which each changed inside
//! collider's box is looked up in; a changed outside collider's box is
//! tested against the inside ones. The pairs found and lost go through the
//! same holding as the inner phase's. Two outside colliders are never
//! paired: their bodies are fixed, which no default `ActiveCollisionTypes`
//! lets meet, and nothing in Flint asks for `FIXED_FIXED`. A collider
//! whose body stops being fixed goes inside, where the inner phase finds
//! its pairs with the inside colliders and the tree its pairs with the
//! outside ones. The inner phase then holds only what moves.

use rapier3d::parry::bounding_volume::{Aabb, BoundingVolume};
use rapier3d::parry::partitioning::{Qbvh, QbvhUpdateWorkspace};
use rapier3d::prelude::*;
use std::collections::{HashMap, HashSet};

/// Past this many box tests (changed outside colliders times the inside
/// ones), the inside boxes are put in a tree for the update instead.
const SCAN_TESTS: usize = 16_384;

/// The default broad phase, holding back pairs that can't touch, with the
/// fixed colliders outside it.
#[derive(Default)]
pub struct HoldingBroadPhase {
    inner: DefaultBroadPhase,
    /// What the inner broad phase said this update
    scratch: Vec<BroadPhasePairEvent>,
    /// Held pairs by each of their colliders, then by the other: both
    /// ways, so a collider's held pairs are found, and one dropped, at once
    held: HashMap<ColliderHandle, HashMap<ColliderHandle, ColliderPair>>,
    /// Every enabled collider this phase has seen, by its handle's index:
    /// its box as last updated and whether it stands outside
    placed: Vec<Option<Placed>>,
    /// How many of `placed` stand outside
    outside: usize,
    /// The outside colliders by their boxes
    tree: Qbvh<ColliderHandle>,
    tree_work: QbvhUpdateWorkspace,
    /// The pairs of an outside and an inside collider whose boxes overlap,
    /// both ways
    outside_pairs: HashMap<ColliderHandle, HashSet<ColliderHandle>>,
    /// Workspaces: the lists the inner phase is given, the colliders whose
    /// box changed this update, a collider's partners found and known, the
    /// inside boxes' tree when many outside ones changed
    kept_in: Vec<ColliderHandle>,
    gone_in: Vec<ColliderHandle>,
    changed: Vec<ColliderHandle>,
    found: Vec<ColliderHandle>,
    known: Vec<ColliderHandle>,
    inside_tree: Qbvh<ColliderHandle>,
    /// Hand everything to Rapier's broad phase as it is, holding nothing,
    /// skipping nothing and keeping nothing outside: what a test compares
    /// against
    #[cfg(test)]
    pub(crate) plain: bool,
}

/// What the phase knows of a collider.
#[derive(Clone, Copy)]
struct Placed {
    handle: ColliderHandle,
    /// Its box as the inner phase would have it: the one pairs are found by
    aabb: Aabb,
    /// Not given to the inner phase
    outside: bool,
}

/// The type of a collider's body; one with no body is fixed.
fn body_type(c: &Collider, bodies: &RigidBodySet) -> RigidBodyType {
    c.parent()
        .and_then(|h| bodies.get(h))
        .map_or(RigidBodyType::Fixed, |b| b.body_type())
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
    let (t1, t2) = (body_type(c1, bodies), body_type(c2, bodies));
    c1.active_collision_types().test(t1, t2) || c2.active_collision_types().test(t1, t2)
}

fn order(pair: &ColliderPair) -> (u32, u32, u32, u32) {
    let (a, b) = pair.collider1.into_raw_parts();
    let (c, d) = pair.collider2.into_raw_parts();
    (a, b, c, d)
}

fn key(handle: &ColliderHandle) -> (u32, u32) {
    handle.into_raw_parts()
}

/// The pair of two colliders, the lower handle first, as the multi-SAP
/// orders a pair's proxies when colliders are made in handle order.
fn pair_of(a: ColliderHandle, b: ColliderHandle) -> ColliderPair {
    if key(&a) <= key(&b) {
        ColliderPair::new(a, b)
    } else {
        ColliderPair::new(b, a)
    }
}

/// A collider's box as the multi-SAP takes it (`handle_modified_collider`):
/// the shape's box loosened by its contact skin and half the prediction
/// distance. Rapier also merges in the box at a soft-CCD body's predicted
/// pose, by a crate-private prediction whose travel is at most the body's
/// `soft_ccd_prediction`; here the box is widened by that travel and by its
/// own diagonal instead, which holds that pose's box for any turn about a
/// centre of mass inside it. A wider box only finds a pair sooner, which
/// the narrow phase then finds no contact in. `None` for a box that isn't
/// finite, which Rapier leaves where it was too.
fn box_of(co: &Collider, bodies: &RigidBodySet, prediction_distance: Real) -> Option<Aabb> {
    let mut aabb = co.compute_collision_aabb(prediction_distance / 2.0);
    if let Some(body) = co.parent().and_then(|h| bodies.get(h)) {
        let soft = body.soft_ccd_prediction();
        if soft > 0.0 && !body.is_fixed() {
            let reach = soft + aabb.extents().norm();
            aabb = aabb.loosened(reach);
        }
    }
    let finite = aabb
        .mins
        .coords
        .iter()
        .chain(aabb.maxs.coords.iter())
        .all(|v| v.is_finite());
    finite.then_some(aabb)
}

/// What a collider is, before and after this update's changes.
enum Seen {
    /// Not placed: disabled, gone, or a box that isn't finite
    Unplaced,
    Outside,
    Inside,
}

impl HoldingBroadPhase {
    /// How many pairs are held back.
    #[cfg(test)]
    pub(crate) fn held(&self) -> usize {
        self.held.values().map(HashMap::len).sum::<usize>() / 2
    }

    /// How many colliders stand outside the inner phase.
    #[cfg(test)]
    pub(crate) fn outside(&self) -> usize {
        self.outside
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

    /// A pair whose boxes began to overlap: handed over, or held.
    fn found_pair(
        &mut self,
        colliders: &ColliderSet,
        bodies: &RigidBodySet,
        pair: ColliderPair,
        events: &mut Vec<BroadPhasePairEvent>,
    ) {
        if can_touch(colliders, bodies, &pair) {
            // A pair held and now able to touch is handed over here, by
            // the event that found it again
            self.release(pair.collider1, pair.collider2);
            events.push(BroadPhasePairEvent::AddPair(pair));
        } else {
            self.hold(pair);
        }
    }

    /// A pair whose boxes parted: a held one is in no narrow phase, so
    /// there is nothing to delete.
    fn lost_pair(&mut self, pair: ColliderPair, events: &mut Vec<BroadPhasePairEvent>) {
        if !self.release(pair.collider1, pair.collider2) {
            events.push(BroadPhasePairEvent::DeletePair(pair));
        }
    }

    fn placed(&self, handle: ColliderHandle) -> Option<&Placed> {
        let (index, _) = handle.into_raw_parts();
        self.placed
            .get(index as usize)?
            .as_ref()
            .filter(|p| p.handle == handle)
    }

    fn placed_mut(&mut self, handle: ColliderHandle) -> Option<&mut Placed> {
        let (index, _) = handle.into_raw_parts();
        self.placed
            .get_mut(index as usize)?
            .as_mut()
            .filter(|p| p.handle == handle)
    }

    fn seen(&self, handle: ColliderHandle) -> Seen {
        match self.placed(handle) {
            Some(p) if p.outside => Seen::Outside,
            Some(_) => Seen::Inside,
            None => Seen::Unplaced,
        }
    }

    /// Drop the outside pairs of a collider without a word: it is gone,
    /// which the narrow phase drops its pairs for, or it has gone inside,
    /// where the inner phase finds them again.
    fn drop_outside_pairs(&mut self, handle: ColliderHandle) {
        if let Some(partners) = self.outside_pairs.remove(&handle) {
            for other in partners {
                if let Some(theirs) = self.outside_pairs.get_mut(&other) {
                    theirs.remove(&handle);
                    if theirs.is_empty() {
                        self.outside_pairs.remove(&other);
                    }
                }
            }
        }
    }

    /// Forget a collider taken away (or disabled, which Rapier hands over
    /// as taken away); whether it stood outside.
    fn unplace(&mut self, gone: ColliderHandle) -> bool {
        let (index, _) = gone.into_raw_parts();
        let Some(slot) = self.placed.get_mut(index as usize) else {
            return false;
        };
        if !slot.is_some_and(|p| p.handle == gone) {
            return false;
        }
        let was = slot.take().is_some_and(|p| p.outside);
        self.drop_outside_pairs(gone);
        if was {
            self.outside -= 1;
            self.tree.remove(gone);
        }
        was
    }

    /// Note a modified collider's box: placing one seen for the first time
    /// outside when its body is fixed, taking one inside whose body no
    /// longer is, and noting each whose box changed in `changed` (one taken
    /// inside counts as changed: the tree finds its outside pairs again).
    /// Whether it stands outside after.
    fn place(
        &mut self,
        handle: ColliderHandle,
        co: &Collider,
        bodies: &RigidBodySet,
        prediction_distance: Real,
    ) -> bool {
        let fixed = body_type(co, bodies) == RigidBodyType::Fixed;
        let Some(aabb) = box_of(co, bodies, prediction_distance) else {
            return matches!(self.seen(handle), Seen::Outside);
        };
        match self.seen(handle) {
            Seen::Outside if !fixed => {
                if let Some(p) = self.placed_mut(handle) {
                    p.aabb = aabb;
                    p.outside = false;
                }
                self.outside -= 1;
                self.tree.remove(handle);
                self.drop_outside_pairs(handle);
                self.changed.push(handle);
                false
            }
            seen @ (Seen::Outside | Seen::Inside) => {
                let outside = matches!(seen, Seen::Outside);
                let p = self.placed_mut(handle).expect("placed");
                if p.aabb != aabb {
                    p.aabb = aabb;
                    self.changed.push(handle);
                    if outside {
                        self.tree.pre_update_or_insert(handle);
                    }
                }
                outside
            }
            Seen::Unplaced => {
                let (index, _) = handle.into_raw_parts();
                let index = index as usize;
                if self.placed.len() <= index {
                    self.placed.resize(index + 1, None);
                }
                self.placed[index] = Some(Placed {
                    handle,
                    aabb,
                    outside: fixed,
                });
                if fixed {
                    self.outside += 1;
                    self.tree.pre_update_or_insert(handle);
                }
                self.changed.push(handle);
                fixed
            }
        }
    }

    /// Bring the tree's boxes up to `placed`.
    fn refit_tree(&mut self) {
        let Self {
            tree,
            tree_work,
            placed,
            ..
        } = self;
        let aabb_of = |h: &ColliderHandle| {
            let (index, _) = h.into_raw_parts();
            placed[index as usize].map_or(Aabb::new_invalid(), |p| p.aabb)
        };
        tree.refit(0.0, tree_work, aabb_of);
        tree.rebalance(0.0, tree_work);
    }

    /// Find and lose the outside pairs of each collider whose box changed,
    /// in the order they changed, each one's partners in handle order: an
    /// inside collider's in the outside tree, an outside one's among the
    /// inside boxes.
    fn update_outside_pairs(
        &mut self,
        colliders: &ColliderSet,
        bodies: &RigidBodySet,
        events: &mut Vec<BroadPhasePairEvent>,
    ) {
        let changed = std::mem::take(&mut self.changed);
        let mut found = std::mem::take(&mut self.found);
        let mut known = std::mem::take(&mut self.known);

        // Many outside colliders changed (a forest arriving): the inside
        // boxes in a tree, for this update
        let outside_changed = changed.iter().filter(|&&h| self.is_outside(h)).count();
        let inside_tree = outside_changed > 0
            && outside_changed * self.placed.iter().flatten().filter(|p| !p.outside).count()
                > SCAN_TESTS;
        if inside_tree {
            let boxes: Vec<(ColliderHandle, Aabb)> = self
                .placed
                .iter()
                .flatten()
                .filter(|p| !p.outside)
                .map(|p| (p.handle, p.aabb))
                .collect();
            self.inside_tree.clear_and_rebuild(boxes.into_iter(), 0.0);
        }

        for &handle in &changed {
            let Some(&me) = self.placed(handle) else {
                continue;
            };
            found.clear();
            if !me.outside {
                self.tree.intersect_aabb(&me.aabb, &mut found);
            } else if inside_tree {
                self.inside_tree.intersect_aabb(&me.aabb, &mut found);
            } else {
                found.extend(
                    self.placed
                        .iter()
                        .flatten()
                        .filter(|p| !p.outside)
                        .map(|p| p.handle),
                );
            }
            // The trees' boxes may be loose: each pair by its exact boxes
            found.retain(|&other| {
                self.placed(other)
                    .is_some_and(|p| p.outside != me.outside && p.aabb.intersects(&me.aabb))
            });
            found.sort_unstable_by_key(key);
            found.dedup();
            known.clear();
            if let Some(partners) = self.outside_pairs.get(&handle) {
                known.extend(partners.iter().copied());
            }
            known.sort_unstable_by_key(key);

            // Both lists in handle order: walk them together
            let (mut i, mut j) = (0, 0);
            while i < found.len() || j < known.len() {
                let (f, k) = (found.get(i).map(key), known.get(j).map(key));
                if k.is_none() || f.is_some_and(|f| Some(f) < k) {
                    let other = found[i];
                    self.outside_pairs.entry(handle).or_default().insert(other);
                    self.outside_pairs.entry(other).or_default().insert(handle);
                    self.found_pair(colliders, bodies, pair_of(handle, other), events);
                    i += 1;
                } else if f.is_none() || k.is_some_and(|k| Some(k) < f) {
                    let other = known[j];
                    for (x, y) in [(handle, other), (other, handle)] {
                        if let Some(theirs) = self.outside_pairs.get_mut(&x) {
                            theirs.remove(&y);
                            if theirs.is_empty() {
                                self.outside_pairs.remove(&x);
                            }
                        }
                    }
                    self.lost_pair(pair_of(handle, other), events);
                    j += 1;
                } else {
                    i += 1;
                    j += 1;
                }
            }
        }
        self.changed = changed;
        self.changed.clear();
        self.found = found;
        self.known = known;
    }

    fn is_outside(&self, handle: ColliderHandle) -> bool {
        matches!(self.seen(handle), Seen::Outside)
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
        // sort its endpoints again: with no proxy's box moved that sort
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

        // Taken away: what stood outside is the tree's, the rest the inner
        // phase's
        let mut gone_in = std::mem::take(&mut self.gone_in);
        gone_in.clear();
        let mut tree_moved = false;
        for &gone in removed_colliders {
            self.forget(gone);
            if self.unplace(gone) {
                tree_moved = true;
            } else {
                gone_in.push(gone);
            }
        }

        // Each modified collider's box; a disabled one is in
        // `removed_colliders` too, and Rapier passes it over here
        let mut kept_in = std::mem::take(&mut self.kept_in);
        kept_in.clear();
        self.changed.clear();
        for &handle in modified_colliders {
            let was_outside = self.is_outside(handle);
            let outside = match colliders.get(handle) {
                Some(co) if co.is_enabled() => {
                    let before = self.changed.len();
                    let outside = self.place(handle, co, bodies, prediction_distance);
                    tree_moved |= (was_outside || outside) && self.changed.len() > before;
                    outside
                }
                _ => was_outside,
            };
            if was_outside && !outside {
                // Gone inside, its body's type changed: Rapier marks that
                // `PARENT_EFFECTIVE_DOMINANCE`, which the multi-SAP passes
                // over, so the collider would have no proxy, and nothing
                // would follow its pairs with inside colliders, until it
                // moved. An awake body moves that step (Rapier poses an
                // active kinematic body and integrates a dynamic one); one
                // asleep might not. Its own pose again is a `POSITION`
                // change and nothing else (it is already in this step's
                // list, so `get_mut` lists it nowhere new)
                if let Some(co) = colliders.get_mut(handle) {
                    let pose = *co.position();
                    co.set_position(pose);
                }
            }
            if !outside {
                kept_in.push(handle);
            }
        }
        if tree_moved {
            self.refit_tree();
        }

        let mut scratch = std::mem::take(&mut self.scratch);
        scratch.clear();
        if !kept_in.is_empty() || !gone_in.is_empty() {
            self.inner.update(
                dt,
                prediction_distance,
                colliders,
                bodies,
                &kept_in,
                &gone_in,
                &mut scratch,
            );
        }
        self.kept_in = kept_in;
        self.gone_in = gone_in;
        for event in scratch.drain(..) {
            match event {
                BroadPhasePairEvent::AddPair(pair) => {
                    self.found_pair(colliders, bodies, pair, events)
                }
                BroadPhasePairEvent::DeletePair(pair) => self.lost_pair(pair, events),
            }
        }
        self.scratch = scratch;

        // The outside pairs, after the inner phase's: the multi-SAP finds a
        // large collider's pairs with a small one last too, in the smaller
        // one's layer
        if !self.changed.is_empty() && (self.outside > 0 || !self.outside_pairs.is_empty()) {
            self.update_outside_pairs(colliders, bodies, events);
        }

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
