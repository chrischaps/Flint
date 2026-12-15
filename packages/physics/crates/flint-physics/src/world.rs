//! Physics world wrapping Rapier 3D

use rapier3d::prelude::*;
use std::sync::atomic::{AtomicU64, Ordering};

/// Where every [`PhysicsWorld::static_generation`] comes from: one counter
/// for the process, so a world made for a new scene never repeats a number
/// an old one had, and a navigation grid baked from the old (#969) can't
/// take the new scene for it.
static NEXT_STATIC_GENERATION: AtomicU64 = AtomicU64::new(1);

fn next_static_generation() -> u64 {
    NEXT_STATIC_GENERATION.fetch_add(1, Ordering::Relaxed)
}

/// The most changes [`PhysicsWorld::static_changes_since`] remembers; a
/// grid further behind than that bakes everything again (#1775).
pub(crate) const STATIC_LOG: usize = 64;

/// Wraps Rapier's physics pipeline and body/collider sets
pub struct PhysicsWorld {
    pub(crate) rigid_body_set: RigidBodySet,
    pub(crate) collider_set: ColliderSet,
    pub(crate) gravity: Vector<Real>,
    pub(crate) integration_parameters: IntegrationParameters,
    pub(crate) physics_pipeline: PhysicsPipeline,
    pub(crate) island_manager: IslandManager,
    /// Rapier's broad phase, holding back pairs that can't touch (#1839)
    pub(crate) broad_phase: crate::broad::HoldingBroadPhase,
    pub(crate) narrow_phase: NarrowPhase,
    pub(crate) impulse_joint_set: ImpulseJointSet,
    pub(crate) multibody_joint_set: MultibodyJointSet,
    pub(crate) ccd_solver: CCDSolver,
    pub(crate) query_pipeline: QueryPipeline,
    /// Colliders added or reshaped since `query_pipeline` last caught up,
    /// by a step or [`catch_up_queries`](Self::catch_up_queries) (#2269)
    queries_behind: Vec<ColliderHandle>,
    /// Colliders removed since then: a catch-up must take them out of the
    /// tree before it refits, which reads every collider of a leaf it
    /// touches
    queries_gone: Vec<ColliderHandle>,
    /// Changes whenever a collider on a fixed body comes, goes or turns
    /// sensor: what a navigation grid is baked from (#969)
    pub(crate) static_generation: u64,
    /// Where the fixed colliders changed, oldest first: each change's box
    /// (world space) and the generation it made (#1775)
    static_changes: std::collections::VecDeque<(u64, Aabb)>,
    /// The generation `static_changes` is complete from: every change
    /// since it is in the log
    static_log_from: u64,

    /// Collision events from the last step
    collision_recv: crossbeam::channel::Receiver<CollisionEvent>,
    /// The step's event handler: those events, and the solve's reading of
    /// the contacts that began a step before (#1772)
    pub(crate) event_handler: crate::contact::Collector,
}

impl PhysicsWorld {
    /// Create a new physics world with Earth's gravity
    /// ([`EARTH`](crate::gravity::EARTH); a scene's entry sets its own, #1774)
    pub fn new() -> Self {
        let [gx, gy, gz] = crate::gravity::EARTH;
        let (collision_send, collision_recv) = crossbeam::channel::unbounded();
        let event_handler = crate::contact::Collector::new(collision_send);

        let static_generation = next_static_generation();
        Self {
            rigid_body_set: RigidBodySet::new(),
            collider_set: ColliderSet::new(),
            gravity: vector![gx, gy, gz],
            integration_parameters: {
                // One solver substep with four internal iterations. Rapier's
                // default TGS profile substeps dynamic bodies but solves each
                // substep against a kinematic body's start-of-step pose, so a
                // joint child trails a script-driven parent by (n-1)/n of the
                // parent's per-step travel. Flint drives vehicles and rigs
                // kinematically and hangs sprung parts on them, which must
                // keep up exactly; stacking piles of loose bodies matters less.
                let mut p = IntegrationParameters::default();
                p.num_solver_iterations = std::num::NonZeroUsize::new(1).unwrap();
                p.num_internal_pgs_iterations = 4;
                p
            },
            physics_pipeline: PhysicsPipeline::new(),
            island_manager: IslandManager::new(),
            broad_phase: crate::broad::HoldingBroadPhase::default(),
            narrow_phase: NarrowPhase::new(),
            impulse_joint_set: ImpulseJointSet::new(),
            multibody_joint_set: MultibodyJointSet::new(),
            ccd_solver: CCDSolver::new(),
            query_pipeline: QueryPipeline::new(),
            queries_behind: Vec::new(),
            queries_gone: Vec::new(),
            static_generation,
            static_changes: std::collections::VecDeque::new(),
            static_log_from: static_generation,
            collision_recv,
            event_handler,
        }
    }

    /// Step the physics simulation by dt seconds
    pub fn step(&mut self, dt: f32) {
        self.integration_parameters.dt = dt;

        self.physics_pipeline.step(
            &self.gravity,
            &self.integration_parameters,
            &mut self.island_manager,
            &mut self.broad_phase,
            &mut self.narrow_phase,
            &mut self.rigid_body_set,
            &mut self.collider_set,
            &mut self.impulse_joint_set,
            &mut self.multibody_joint_set,
            &mut self.ccd_solver,
            Some(&mut self.query_pipeline),
            &(),
            &self.event_handler,
        );
        // Rapier's step brought the pipeline up to every change since the
        // last one (the collider set keeps its own list)
        self.queries_behind.clear();
        self.queries_gone.clear();
    }

    /// Bring Rapier's query pipeline up to the colliders added, reshaped
    /// and removed since the last step (#2269), so a ray cast before the
    /// next step meets a collider made between steps: a streamed tile's
    /// heightfield, a chunk's bodies, the scene's own before its first
    /// step. Rapier updates the pipeline only inside a step. With nothing
    /// changed it is two length checks. Returns whether it did anything.
    pub fn catch_up_queries(&mut self) -> bool {
        if self.queries_behind.is_empty() && self.queries_gone.is_empty() {
            return false;
        }
        // What the step's own update does: removals first, then each
        // collider still in the set marked, then one refit and rebalance
        self.query_pipeline.update_incremental(
            &self.collider_set,
            &self.queries_behind,
            &self.queries_gone,
            true,
        );
        self.queries_behind.clear();
        self.queries_gone.clear();
        true
    }

    /// A collider's shape or place on its body changed outside a step:
    /// the next [`catch_up_queries`](Self::catch_up_queries) refits it.
    pub(crate) fn queries_reshaped(&mut self, handle: ColliderHandle) {
        self.queries_behind.push(handle);
    }

    /// Drain collision events from the last step
    pub fn drain_collision_events(&self) -> Vec<CollisionEvent> {
        let mut events = Vec::new();
        while let Ok(event) = self.collision_recv.try_recv() {
            events.push(event);
        }
        events
    }

    /// Insert a rigid body and return its handle
    pub fn insert_rigid_body(&mut self, body: RigidBody) -> RigidBodyHandle {
        self.rigid_body_set.insert(body)
    }

    /// Insert a collider attached to a rigid body
    pub fn insert_collider_with_parent(
        &mut self,
        collider: Collider,
        parent: RigidBodyHandle,
    ) -> ColliderHandle {
        let fixed = self.is_fixed_body(parent);
        let handle =
            self.collider_set
                .insert_with_parent(collider, parent, &mut self.rigid_body_set);
        self.queries_behind.push(handle);
        if fixed {
            // Placed on its body by the insert
            let region = self.collider_set[handle].compute_aabb();
            self.touch_static(region);
        }
        handle
    }

    /// A number that changes whenever the fixed colliders change (one
    /// added, removed or made a sensor), and is never the same for two
    /// worlds.
    pub fn static_generation(&self) -> u64 {
        self.static_generation
    }

    /// The fixed colliders changed within `region` (world space): a
    /// collider there came, went, turned sensor or changed shape.
    pub(crate) fn touch_static(&mut self, region: Aabb) {
        self.static_generation = next_static_generation();
        self.static_changes
            .push_back((self.static_generation, region));
        if self.static_changes.len() > STATIC_LOG {
            if let Some((generation, _)) = self.static_changes.pop_front() {
                self.static_log_from = generation;
            }
        }
    }

    /// Where the fixed colliders changed since `generation`, one box a
    /// change, for something baked from them at that generation (a
    /// navigation grid) to redo only there. `None` when that generation
    /// isn't one this world had, or is older than the log remembers
    /// ([`STATIC_LOG`] changes): the caller starts again. Generations are
    /// unique to the process, so one from another world is never taken
    /// for this one's.
    pub(crate) fn static_changes_since(&self, generation: u64) -> Option<Vec<Aabb>> {
        if generation == self.static_log_from {
            return Some(self.static_changes.iter().map(|&(_, b)| b).collect());
        }
        let at = self
            .static_changes
            .iter()
            .position(|&(g, _)| g == generation)?;
        Some(
            self.static_changes
                .iter()
                .skip(at + 1)
                .map(|&(_, b)| b)
                .collect(),
        )
    }

    fn is_fixed_body(&self, handle: RigidBodyHandle) -> bool {
        self.rigid_body_set
            .get(handle)
            .is_some_and(|b| b.body_type().is_fixed())
    }

    /// Whether a collider hangs on a fixed body.
    pub(crate) fn is_fixed_collider(&self, handle: ColliderHandle) -> bool {
        self.collider_set
            .get(handle)
            .and_then(|c| c.parent())
            .is_some_and(|b| self.is_fixed_body(b))
    }

    /// Remove a rigid body and its attached colliders
    pub fn remove_rigid_body(&mut self, handle: RigidBodyHandle) {
        if self.is_fixed_body(handle) {
            let regions: Vec<Aabb> = self.rigid_body_set[handle]
                .colliders()
                .iter()
                .filter_map(|&c| self.collider_set.get(c))
                .map(|c| c.compute_aabb())
                .collect();
            for region in regions {
                self.touch_static(region);
            }
        }
        if let Some(body) = self.rigid_body_set.get(handle) {
            self.queries_gone.extend_from_slice(body.colliders());
        }
        self.rigid_body_set.remove(
            handle,
            &mut self.island_manager,
            &mut self.collider_set,
            &mut self.impulse_joint_set,
            &mut self.multibody_joint_set,
            true,
        );
    }

    /// Remove a standalone collider
    pub fn remove_collider(&mut self, handle: ColliderHandle) {
        if self.is_fixed_collider(handle) {
            let region = self.collider_set[handle].compute_aabb();
            self.touch_static(region);
        }
        if self.collider_set.contains(handle) {
            self.queries_gone.push(handle);
        }
        self.collider_set.remove(
            handle,
            &mut self.island_manager,
            &mut self.rigid_body_set,
            true,
        );
    }

    /// Insert an impulse joint between two bodies (`body1` = parent, `body2` = child)
    pub fn insert_impulse_joint(
        &mut self,
        body1: RigidBodyHandle,
        body2: RigidBodyHandle,
        data: impl Into<GenericJoint>,
    ) -> ImpulseJointHandle {
        self.impulse_joint_set.insert(body1, body2, data, true)
    }

    /// Remove an impulse joint, waking its bodies
    pub fn remove_impulse_joint(&mut self, handle: ImpulseJointHandle) {
        self.impulse_joint_set.remove(handle, true);
    }

    /// Mutable access to an impulse joint (motor targets, limits)
    pub fn get_impulse_joint_mut(
        &mut self,
        handle: ImpulseJointHandle,
    ) -> Option<&mut ImpulseJoint> {
        self.impulse_joint_set.get_mut(handle)
    }

    /// Number of live impulse joints
    pub fn impulse_joint_count(&self) -> usize {
        self.impulse_joint_set.len()
    }

    /// Get a rigid body by handle
    pub fn get_rigid_body(&self, handle: RigidBodyHandle) -> Option<&RigidBody> {
        self.rigid_body_set.get(handle)
    }

    /// Get a mutable rigid body by handle
    pub fn get_rigid_body_mut(&mut self, handle: RigidBodyHandle) -> Option<&mut RigidBody> {
        self.rigid_body_set.get_mut(handle)
    }

    /// Cast a ray and return the first hit, of the colliders `groups` lets
    /// through (`None`: every one)
    pub fn cast_ray(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        exclude_collider: Option<ColliderHandle>,
        groups: Option<InteractionGroups>,
    ) -> Option<RaycastHit> {
        let ray = Ray::new(
            point![origin[0], origin[1], origin[2]],
            vector![direction[0], direction[1], direction[2]],
        );

        let predicate = |handle: ColliderHandle, _collider: &rapier3d::prelude::Collider| -> bool {
            if let Some(exclude) = exclude_collider {
                handle != exclude
            } else {
                true
            }
        };
        let mut filter = QueryFilter::default().predicate(&predicate);
        if let Some(groups) = groups {
            filter = filter.groups(groups);
        }

        self.query_pipeline
            .cast_ray_and_get_normal(
                &self.rigid_body_set,
                &self.collider_set,
                &ray,
                max_distance,
                true,
                filter,
            )
            .map(|(collider_handle, intersection)| {
                let point = ray.point_at(intersection.time_of_impact);
                RaycastHit {
                    collider_handle,
                    distance: intersection.time_of_impact,
                    point: [point.x, point.y, point.z],
                    normal: [
                        intersection.normal.x,
                        intersection.normal.y,
                        intersection.normal.z,
                    ],
                }
            })
    }
}

/// Result of a raycast query
#[derive(Debug, Clone)]
pub struct RaycastHit {
    pub collider_handle: ColliderHandle,
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

impl Default for PhysicsWorld {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_create_physics_world() {
        let world = PhysicsWorld::new();
        assert_eq!(world.rigid_body_set.len(), 0);
        assert_eq!(world.collider_set.len(), 0);
    }

    #[test]
    fn test_insert_body_and_collider() {
        let mut world = PhysicsWorld::new();

        let body = RigidBodyBuilder::dynamic()
            .translation(vector![0.0, 5.0, 0.0])
            .build();
        let handle = world.insert_rigid_body(body);

        let collider = ColliderBuilder::ball(0.5).build();
        world.insert_collider_with_parent(collider, handle);

        assert_eq!(world.rigid_body_set.len(), 1);
        assert_eq!(world.collider_set.len(), 1);
    }

    #[test]
    fn test_gravity_simulation() {
        let mut world = PhysicsWorld::new();

        let body = RigidBodyBuilder::dynamic()
            .translation(vector![0.0, 10.0, 0.0])
            .build();
        let handle = world.insert_rigid_body(body);

        let collider = ColliderBuilder::ball(0.5).build();
        world.insert_collider_with_parent(collider, handle);

        let initial_y = world.get_rigid_body(handle).unwrap().translation().y;

        // Step several times
        for _ in 0..60 {
            world.step(1.0 / 60.0);
        }

        let final_y = world.get_rigid_body(handle).unwrap().translation().y;

        // Object should have fallen due to gravity
        assert!(final_y < initial_y);
    }
}
