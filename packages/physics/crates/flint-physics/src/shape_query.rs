//! Shapes asked of the world (#2348): a sphere swept along a line, and what
//! a sphere or a box overlaps. A thick bolt, a proximity fuse, a blast, "is
//! there room here": each one query against the last step's pipeline, as a
//! ray is, in place of a script's loop over every entity.
//!
//! A [`ShapeQuery`] says which colliders a query may meet: a layer mask (as
//! [`PhysicsSystem::raycast_masked`]'s), entities left out, and whether
//! sensors count. [`PhysicsSystem::raycast_with`] is the ray with the same
//! filter.

use crate::{EntityRaycastHit, LayerMask, PhysicsSystem};
use flint_core::EntityId;
use rapier3d::parry::query::ShapeCastOptions;
use rapier3d::prelude::*;

/// Which colliders a query meets.
#[derive(Debug, Clone, PartialEq)]
pub struct ShapeQuery {
    /// Only the colliders on a layer of the mask (`None`: every layer).
    /// Their own masks don't matter: a query is on every layer.
    pub mask: Option<LayerMask>,
    /// Entities whose colliders are left out: the one that asks, the ship
    /// that fired.
    pub ignore: Vec<EntityId>,
    /// Whether a sensor is met.
    pub sensors: bool,
}

impl ShapeQuery {
    /// Every solid collider and every sensor: what a ray meets.
    pub fn everything() -> Self {
        ShapeQuery {
            mask: None,
            ignore: Vec::new(),
            sensors: true,
        }
    }

    /// Every solid collider, no sensor: what an overlap finds unasked.
    pub fn solids() -> Self {
        ShapeQuery {
            sensors: false,
            ..Self::everything()
        }
    }
}

impl PhysicsSystem {
    /// Run `ask` with the Rapier filter `query` is.
    fn with_filter<R>(&self, query: &ShapeQuery, ask: impl FnOnce(QueryFilter) -> R) -> R {
        let ignored: Vec<ColliderHandle> = query
            .ignore
            .iter()
            .filter_map(|e| self.sync.collider_map.get(e).copied())
            .collect();
        let predicate = |handle: ColliderHandle, _: &Collider| !ignored.contains(&handle);
        let mut filter = QueryFilter::default();
        if !ignored.is_empty() {
            filter = filter.predicate(&predicate);
        }
        if let Some(mask) = query.mask {
            filter = filter.groups(mask.query_groups());
        }
        if !query.sensors {
            filter = filter.exclude_sensors();
        }
        ask(filter)
    }

    /// [`raycast_masked`](Self::raycast_masked) with a [`ShapeQuery`]'s
    /// filter: several entities left out, sensors or not.
    pub fn raycast_with(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        query: &ShapeQuery,
    ) -> Option<EntityRaycastHit> {
        let ray = Ray::new(Point::from(origin), Vector::from(direction));
        let w = &self.physics_world;
        let (handle, hit) = self.with_filter(query, |filter| {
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
            point: point.into(),
            normal: hit.normal.into(),
        })
    }

    /// Sweep a sphere of `radius` from `origin` along `direction` (any
    /// length but zero) for up to `max_distance` metres, and say what it
    /// touches first: `distance` is how far its centre travelled, `point`
    /// where the two touch and `normal` the surface's there, towards the
    /// sphere. One that starts touching something is a hit at distance 0,
    /// its point and normal the nearest surface's when Parry can tell and
    /// the origin and the way back when it can't.
    pub fn sphere_cast(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        radius: f32,
        query: &ShapeQuery,
    ) -> Option<EntityRaycastHit> {
        let dir = Vector::from(direction);
        let len = dir.norm();
        let all = [len, max_distance, radius, origin[0], origin[1], origin[2]];
        if all.iter().any(|v| !v.is_finite()) || len < 1e-8 || max_distance < 0.0 {
            return None;
        }
        let dir = dir / len;
        let ball = Ball::new(radius.max(0.0));
        let start = Isometry::translation(origin[0], origin[1], origin[2]);
        let options = ShapeCastOptions {
            max_time_of_impact: max_distance,
            target_distance: 0.0,
            stop_at_penetration: true,
            compute_impact_geometry_on_penetration: true,
        };
        let w = &self.physics_world;
        let (handle, hit) = self.with_filter(query, |filter| {
            w.query_pipeline.cast_shape(
                &w.rigid_body_set,
                &w.collider_set,
                &start,
                &dir,
                &ball,
                options,
                filter,
            )
        })?;
        let entity_id = self.sync.entity_of(handle)?;
        // The collider's witness and normal are the world's (Rapier's
        // pipeline is the first shape, in world space)
        let (mut point, mut normal) = (hit.witness1, hit.normal1.into_inner());
        let known = point.coords.iter().all(|v| v.is_finite())
            && (normal.norm() - 1.0).abs() < 1e-3;
        if !known {
            point = Point::from(origin);
            normal = -dir;
        }
        Some(EntityRaycastHit {
            entity_id,
            distance: hit.time_of_impact,
            point: point.into(),
            normal: normal.into(),
        })
    }

    /// The entities whose colliders touch a sphere, each once, in id order
    /// (a script's are in name order, as every entity list it gets).
    pub fn overlap_sphere(&self, centre: [f32; 3], radius: f32, query: &ShapeQuery) -> Vec<EntityId> {
        if !radius.is_finite() || centre.iter().any(|v| !v.is_finite()) {
            return Vec::new();
        }
        self.overlap_shape(centre, &Ball::new(radius.max(0.0)), query)
    }

    /// The entities whose colliders touch a box along the world's axes,
    /// `half` its half extents.
    pub fn overlap_box(&self, centre: [f32; 3], half: [f32; 3], query: &ShapeQuery) -> Vec<EntityId> {
        if centre.iter().chain(&half).any(|v| !v.is_finite()) {
            return Vec::new();
        }
        let half = vector![half[0].abs(), half[1].abs(), half[2].abs()];
        self.overlap_shape(centre, &Cuboid::new(half), query)
    }

    fn overlap_shape(&self, centre: [f32; 3], shape: &dyn Shape, query: &ShapeQuery) -> Vec<EntityId> {
        let at = Isometry::translation(centre[0], centre[1], centre[2]);
        let w = &self.physics_world;
        let mut found = Vec::new();
        self.with_filter(query, |filter| {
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
        // Rapier answers in its own order, and an entity may hold more than
        // one collider
        found.sort_unstable();
        found.dedup();
        found
    }
}
