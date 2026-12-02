//! Where and how hard a contact began (#1772): read from the solve that
//! first pushed the two apart, so the impulse is the impact's.
//!
//! Rapier's step runs its collision pass twice: before the solve, and again
//! after the bodies have moved, so queries see where they ended. The second
//! raises `CollisionEvent::Started` when a pair first has a solver contact,
//! which is a prediction: the two will touch within the next step's travel.
//! Nothing has pushed them apart yet and every point's impulse is 0. The
//! next step's solve stops them, and Rapier hands each pair that took an
//! impulse to [`Collector::handle_contact_force_event`] right after it,
//! before that step's closing collision pass (which drops the points of a
//! ball that bounced clear). So `step_and_publish` holds each pair that
//! started as a [`Starting`], asks the collector to measure it in the next
//! step ([`Collector::expect`]), and publishes its `CollisionStarted` after
//! that step: the step the bodies met, one after the prediction. A pair the
//! next solve didn't touch is published with the predicted point and normal
//! and an impulse of 0.
//!
//! Every made collider asks for `CONTACT_FORCE_EVENTS` (threshold 0) so the
//! solver calls the collector; with no start waiting, a call is one atomic
//! load.
//!
//! What a body is touching now, rather than what began, is
//! [`PhysicsSystem::contacts_of`] (#1649): the same measure over the pairs
//! Rapier's narrow phase holds, for a package's fixed step to read.

use crate::PhysicsSystem;
use flint_core::EntityId;
use flint_runtime::Contact;
use rapier3d::prelude::*;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;

/// A contact the last step's collision pass began, to be published after
/// the next step's solve (the module's doc).
pub(crate) struct Starting {
    pub h1: ColliderHandle,
    pub h2: ColliderHandle,
    pub entity_a: EntityId,
    pub entity_b: EntityId,
    /// What the pass that began it saw: the point and normal, no impulse
    pub predicted: Option<Contact>,
}

/// The step's event handler: collision events onto a channel, as Rapier's
/// `ChannelEventCollector` does, and the starts' measurements.
pub(crate) struct Collector {
    collisions: crossbeam::channel::Sender<CollisionEvent>,
    /// Whether any pair is waiting, read before the lock
    waiting: AtomicBool,
    meetings: Mutex<Vec<Meeting>>,
}

struct Meeting {
    h1: ColliderHandle,
    h2: ColliderHandle,
    met: Option<Contact>,
}

impl Collector {
    pub fn new(collisions: crossbeam::channel::Sender<CollisionEvent>) -> Self {
        Self {
            collisions,
            waiting: AtomicBool::new(false),
            meetings: Mutex::new(Vec::new()),
        }
    }

    /// Measure these pairs in the coming step's solve.
    pub fn expect(&self, pairs: impl Iterator<Item = (ColliderHandle, ColliderHandle)>) {
        let mut meetings = self.lock();
        meetings.clear();
        meetings.extend(pairs.map(|(h1, h2)| Meeting { h1, h2, met: None }));
        self.waiting.store(!meetings.is_empty(), Ordering::Relaxed);
    }

    /// What the solve measured of each pair [`Self::expect`] named, in its
    /// order (`None`: the solve didn't touch it).
    pub fn take(&self) -> Vec<Option<Contact>> {
        self.waiting.store(false, Ordering::Relaxed);
        self.lock().drain(..).map(|m| m.met).collect()
    }

    fn lock(&self) -> std::sync::MutexGuard<'_, Vec<Meeting>> {
        self.meetings.lock().unwrap_or_else(|e| e.into_inner())
    }
}

impl EventHandler for Collector {
    fn handle_collision_event(
        &self,
        _bodies: &RigidBodySet,
        _colliders: &ColliderSet,
        event: CollisionEvent,
        _: Option<&ContactPair>,
    ) {
        let _ = self.collisions.send(event);
    }

    fn handle_contact_force_event(
        &self,
        _dt: Real,
        _bodies: &RigidBodySet,
        colliders: &ColliderSet,
        pair: &ContactPair,
        _total_force_magnitude: Real,
    ) {
        if !self.waiting.load(Ordering::Relaxed) {
            return;
        }
        let (c1, c2) = (pair.collider1, pair.collider2);
        for m in self.lock().iter_mut() {
            if (m.h1, m.h2) == (c1, c2) || (m.h1, m.h2) == (c2, c1) {
                m.met = measure(pair, colliders, m.h1);
            }
        }
    }
}

/// The contact `pair` holds, seen from `h1`: the points weighted by the
/// normal impulse each took (the deepest point when none took any), the
/// normal from `h1` towards the other (that of the manifold that took the
/// most), and the impulse summed over every point, N s. `None` when the
/// pair has no points.
///
/// A point's impulse is its `warmstart_impulse`, not its `impulse` (#1649):
/// Rapier 0.22's solver seeds a contact's accumulator with the warm start
/// (the last step's impulse) at the first substep, then solves on from that
/// same warm start, so `data.impulse` is the warm start plus the step's own:
/// twice the weight for a body at rest. `warmstart_impulse` is the last
/// substep's impulse, which with `PhysicsWorld`'s one substep is the
/// step's whole. A point's first solve has no warm start, so there the two
/// are equal and a contact's start (#1772) reads as it always did.
pub(crate) fn measure(
    pair: &ContactPair,
    colliders: &ColliderSet,
    h1: ColliderHandle,
) -> Option<Contact> {
    let co1 = colliders.get(pair.collider1)?;
    let co2 = colliders.get(pair.collider2)?;

    let mut impulse = 0.0;
    let mut weighted = Vector::zeros();
    let mut deepest: Option<(Real, Point<Real>)> = None;
    let mut normal: Option<(Real, Vector<Real>)> = None;
    for m in &pair.manifolds {
        if m.points.is_empty() {
            continue;
        }
        let pos1 = m
            .subshape_pos1
            .map_or(*co1.position(), |s| co1.position() * s);
        let pos2 = m
            .subshape_pos2
            .map_or(*co2.position(), |s| co2.position() * s);
        let mut taken = 0.0;
        for p in &m.points {
            let at = (pos1 * p.local_p1).coords + (pos2 * p.local_p2).coords;
            let at = Point::from(at * 0.5);
            let j = p.data.warmstart_impulse.max(0.0);
            weighted += at.coords * j;
            taken += j;
            if deepest.is_none_or(|(d, _)| p.dist < d) {
                deepest = Some((p.dist, at));
            }
        }
        impulse += taken;
        if normal.is_none_or(|(most, _)| taken > most) {
            normal = Some((taken, m.data.normal));
        }
    }
    let (_, deepest) = deepest?;
    let (_, mut normal) = normal?;
    let point = if impulse > 0.0 {
        Point::from(weighted / impulse)
    } else {
        deepest
    };
    // A manifold's normal is from the pair's collider1, which needn't be h1
    if pair.collider1 != h1 {
        normal = -normal;
    }
    Some(Contact {
        point: [point.x, point.y, point.z],
        normal: [normal.x, normal.y, normal.z],
        impulse,
    })
}

/// One thing a body is touching, as the last step left it (#1649):
/// [`PhysicsSystem::contacts_of`]'s answer.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct BodyContact {
    /// The entity touched (a host's trimesh or heightfield is its entity's)
    pub other: EntityId,
    /// Where they touch, the normal from the body towards `other`, and the
    /// impulse the last step's solve pushed the two apart with, N s: about
    /// the body's weight times the step for one resting on `other`, about
    /// its mass times the speed it lost for one that hit it in that step.
    /// 0 for a touch no solve has met yet: a prediction (next doc).
    pub contact: Contact,
}

impl PhysicsSystem {
    /// What an entity's body is touching as of the last step: one entry
    /// for each collider pair Rapier holds an active contact for (sensors
    /// are never among them), ordered by `other`, so a run reads them in
    /// the same order every time. Empty before the body's first step, and
    /// for an entity with no body or collider.
    ///
    /// A touch is listed from the step whose closing collision pass
    /// predicted it, one step before its `CollisionStarted` is published
    /// (the module's doc): that once its impulse is 0, the two not yet
    /// met. From the next step it is the solve's, until the step whose
    /// `CollisionEnded` is published.
    ///
    /// A package's `fixed_update` (ADR 0137 3a: `flint_physics::of
    /// (ctx.resources)`) reads it before the step it pushes into, so it is
    /// what the last step's solve did, as [`queries`](Self::queries) is
    /// that step's pipeline: a vehicle's `contact_normal` and `impact`.
    pub fn contacts_of(&self, entity: EntityId) -> Vec<BodyContact> {
        let w = &self.physics_world;
        // The body's colliders, or the entity's own one when it has no
        // body (a host's trimesh)
        let on_body = self
            .body_of(entity)
            .and_then(|b| w.rigid_body_set.get(b))
            .map_or(&[][..], |b| b.colliders());
        let alone = if on_body.is_empty() {
            self.collider_of(entity)
        } else {
            None
        };
        let mut out = Vec::new();
        for own in on_body.iter().copied().chain(alone) {
            for pair in w.narrow_phase.contact_pairs_with(own) {
                if !pair.has_any_active_contact {
                    continue;
                }
                let theirs = if pair.collider1 == own {
                    pair.collider2
                } else {
                    pair.collider1
                };
                let Some(other) = self.sync.entity_of(theirs) else {
                    continue;
                };
                if let Some(contact) = measure(pair, &w.collider_set, own) {
                    out.push(BodyContact { other, contact });
                }
            }
        }
        out.sort_by_key(|c| c.other);
        out
    }
}
