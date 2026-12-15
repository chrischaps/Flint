//! Shape queries over the last step's pipeline, caught up since (#2348, #2269): a sphere swept
//! along a line, what a sphere or a box overlaps, and a ray that leaves
//! named entities out. What a script's `sphere_cast`, `overlap_sphere`,
//! `overlap_box` and `raycast` with options ask (`player/module.rs`).
//!
//! Each only reads: none changes the world, so a capture may ask them too
//! (it lends no physics, and they answer nothing there). Like every
//! query, a collider made since the last step isn't in the pipeline yet.

use crate::{EntityRaycastHit, LayerMask, PhysicsSystem};
use flint_core::EntityId;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::prelude::*;

/// What a query meets and leaves out (#2348). `Default` meets every
/// collider but sensors and leaves nothing out.
#[derive(Debug, Clone, Default, PartialEq)]
#[non_exhaustive]
pub struct QueryOptions {
    /// Only the colliders on a layer of this mask (`None`: every layer).
    /// As a ray's, the colliders' own masks don't matter.
    pub mask: Option<LayerMask>,
    /// Entities whose colliders the query passes through: the asker's
    /// own ship, the bolt's shooter.
    pub ignore: Vec<EntityId>,
    /// Whether sensors (`is_sensor` colliders: triggers, zones) count.
    pub sensors: bool,
}

impl QueryOptions {
    /// Every collider but sensors, none left out.
    pub fn new() -> Self {
        Self::default()
    }

    /// Only the colliders on a layer of `mask`.
    pub fn with_mask(mut self, mask: Option<LayerMask>) -> Self {
        self.mask = mask;
        self
    }

    /// Leave `entity`'s colliders out too.
    pub fn ignoring(mut self, entity: EntityId) -> Self {
        self.ignore.push(entity);
        self
    }

    /// Count sensors or not.
    pub fn with_sensors(mut self, sensors: bool) -> Self {
        self.sensors = sensors;
        self
    }
}

impl PhysicsSystem {
    /// Run `f` with the Rapier filter `options` make.
    fn with_filter<R>(&self, options: &QueryOptions, f: impl FnOnce(QueryFilter) -> R) -> R {
        let ignore = &options.ignore;
        let predicate = |handle: ColliderHandle, _: &Collider| match self.sync.entity_of(handle) {
            Some(entity) => !ignore.contains(&entity),
            None => true,
        };
        let mut filter = QueryFilter::default();
        if !ignore.is_empty() {
            filter = filter.predicate(&predicate);
        }
        if !options.sensors {
            filter = filter.exclude_sensors();
        }
        if let Some(mask) = options.mask {
            filter = filter.groups(mask.query_groups());
        }
        f(filter)
    }

    /// The nearest collider a ray meets, as [`raycast_masked`](Self::raycast_masked)
    /// with the entities `options` name left out. `distance` is in lengths
    /// of `direction`, as a ray's always was.
    pub fn raycast_with(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        options: &QueryOptions,
    ) -> Option<EntityRaycastHit> {
        let ray = Ray::new(
            point![origin[0], origin[1], origin[2]],
            vector![direction[0], direction[1], direction[2]],
        );
        let w = &self.physics_world;
        let (handle, hit) = self.with_filter(options, |filter| {
            w.query_pipeline.cast_ray_and_get_normal(
                &w.rigid_body_set,
                &w.collider_set,
                &ray,
                max_distance,
                true,
                filter,
            )
        })?;
        let point = ray.point_at(hit.time_of_impact);
        Some(EntityRaycastHit {
            entity_id: self.sync.entity_of(handle)?,
            distance: hit.time_of_impact,
            point: [point.x, point.y, point.z],
            normal: [hit.normal.x, hit.normal.y, hit.normal.z],
        })
    }

    /// The first collider a sphere of `radius` meets swept from `origin`
    /// along `direction` (any length; zero meets nothing) for
    /// `max_distance` metres: a bolt with width, a wingtip's sweep.
    /// `distance` is how far the centre went, in metres; `point` is where
    /// it touched, on the collider, and `normal` the collider's surface
    /// there, facing the sphere. A sphere that starts touching something
    /// meets it at distance 0.
    pub fn sphere_cast(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        radius: f32,
        options: &QueryOptions,
    ) -> Option<EntityRaycastHit> {
        let dir = vector![direction[0], direction[1], direction[2]];
        let len = dir.norm();
        // Each false for NaN too
        let asked = len > 1e-8 && max_distance >= 0.0 && radius >= 0.0;
        if !asked {
            return None;
        }
        let shape = Ball::new(radius);
        let at = Isometry::translation(origin[0], origin[1], origin[2]);
        let cast = ShapeCastOptions {
            max_time_of_impact: max_distance,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let w = &self.physics_world;
        let (handle, hit) = self.with_filter(options, |filter| {
            w.query_pipeline.cast_shape(
                &w.rigid_body_set,
                &w.collider_set,
                &at,
                &(dir / len),
                &shape,
                cast,
                filter,
            )
        })?;
        // Witness and normal 1 are the world collider's, in world space
        let (p, n) = (hit.witness1, hit.normal1);
        Some(EntityRaycastHit {
            entity_id: self.sync.entity_of(handle)?,
            distance: hit.time_of_impact,
            point: [p.x, p.y, p.z],
            normal: [n.x, n.y, n.z],
        })
    }

    /// Every entity with a collider touching a sphere, each once, in
    /// entity-id order (a script sorts them by name).
    pub fn overlap_sphere(
        &self,
        centre: [f32; 3],
        radius: f32,
        options: &QueryOptions,
    ) -> Vec<EntityId> {
        let asked = radius >= 0.0; // false for NaN
        if !asked {
            return Vec::new();
        }
        self.overlapping(centre, &Ball::new(radius), options)
    }

    /// Every entity with a collider touching an axis-aligned box of these
    /// half extents, each once, in entity-id order: the 3D `overlap_rect`.
    pub fn overlap_box(
        &self,
        centre: [f32; 3],
        half_extents: [f32; 3],
        options: &QueryOptions,
    ) -> Vec<EntityId> {
        if !half_extents.iter().all(|h| *h >= 0.0) {
            return Vec::new();
        }
        let [hx, hy, hz] = half_extents;
        self.overlapping(centre, &Cuboid::new(vector![hx, hy, hz]), options)
    }

    fn overlapping(
        &self,
        centre: [f32; 3],
        shape: &dyn Shape,
        options: &QueryOptions,
    ) -> Vec<EntityId> {
        let at = Isometry::translation(centre[0], centre[1], centre[2]);
        let w = &self.physics_world;
        let mut found = Vec::new();
        self.with_filter(options, |filter| {
            w.query_pipeline.intersections_with_shape(
                &w.rigid_body_set,
                &w.collider_set,
                &at,
                shape,
                filter,
                |handle| {
                    found.extend(self.sync.entity_of(handle));
                    true
                },
            )
        });
        // Rapier answers in its tree's order; an entity with a body and a
        // host's surface on it would be listed twice
        found.sort_unstable();
        found.dedup();
        found
    }
}
