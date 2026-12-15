//! Flint Physics - Rapier 3D integration
//!
//! Provides physics simulation for the Flint engine:
//! - `PhysicsWorld` — wraps Rapier pipeline, body/collider sets
//! - `PhysicsSync` — bridges Flint's dynamic TOML components with Rapier bodies
//! - `PhysicsSystem` — the fixed-step simulation the player steps; its contacts go
//!   into the caller's `EventBus`

mod between;
#[cfg(test)]
mod between_tests;
mod broad;
#[cfg(test)]
mod catch_up_tests;
/// The names of physics' components (#1688), the one spelling its readers
/// and the packages that read them use: the kernel names none of them
/// since the scene pass's rules about them became `collider.toml`'s own.
pub mod components {
    /// `schemas/components/rigidbody.toml`.
    pub const RIGIDBODY: &str = "rigidbody";
    /// `schemas/components/collider.toml`.
    pub const COLLIDER: &str = "collider";
    /// `schemas/components/joint.toml`. Still flint-core's too: the
    /// kernel's `set_joint_target` and `get_joint_target` read it.
    pub use flint_core::components::JOINT;
}
mod contact;
pub mod debug_view;
pub mod gravity;
pub mod layers;
pub mod nav;
/// The package's share of the player (#1617): what `[rust] player` names.
#[cfg(feature = "player")]
pub mod player;
mod push;
mod query;
pub mod sync;
pub mod world;

#[cfg(test)]
mod body_tests;
#[cfg(test)]
mod ccd_tests;
#[cfg(test)]
mod change_tests;
#[cfg(test)]
mod combine_tests;
#[cfg(test)]
mod contact_tests;
#[cfg(test)]
mod debug_view_tests;
#[cfg(test)]
mod gravity_tests;
#[cfg(test)]
mod heightfield_tests;
mod held;
#[cfg(test)]
mod held_tests;
#[cfg(test)]
mod joint_tests;
#[cfg(test)]
mod layer_tests;
#[cfg(test)]
mod mass_tests;
#[cfg(test)]
mod mesh_edge_tests;
#[cfg(test)]
mod nav_tests;
#[cfg(test)]
mod order_tests;
#[cfg(test)]
mod place_tests;
#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod query_tests;
#[cfg(test)]
mod still_tests;
#[cfg(test)]
mod touch_tests;

use flint_core::resources::Resources;
use flint_core::{EntityId, Result};
use flint_ecs::FlintWorld;
use flint_runtime::{EventBus, GameEvent};
pub use layers::{CollisionLayers, LayerError, LayerMask};
pub use nav::{NavGrid, NavSettings, NavStats};
pub use push::Push;
pub use query::QueryOptions;
use rapier3d::control::{CharacterLength, KinematicCharacterController};
use rapier3d::prelude::*;
use std::sync::Arc;
use sync::PhysicsSync;
use world::PhysicsWorld;

pub use contact::BodyContact;

/// Rapier, as this crate builds it, so a package reaches the same version
/// (ADR 0137 section 3a; `flint_package::physics::rapier` until #1616).
pub use rapier3d as rapier;

/// Physics' state in the run's resources (ADR 0138 decision 1, #1616):
/// what a package that requires physics reads at any stage, and what the
/// player keeps it in. `None` in a run without physics.
pub fn of(resources: &Resources) -> Option<&PhysicsSystem> {
    resources.get::<PhysicsSystem>()
}

/// [`of`], to change: a fixed step's forces, a vehicle's controller.
pub fn of_mut(resources: &mut Resources) -> Option<&mut PhysicsSystem> {
    resources.get_mut::<PhysicsSystem>()
}

/// Rapier's sets, lent at once by [`PhysicsSystem::rapier_mut`]: the
/// bodies to change, beside the colliders and the queries to read.
pub struct RapierSets<'a> {
    pub bodies: &'a mut RigidBodySet,
    pub colliders: &'a ColliderSet,
    pub queries: &'a QueryPipeline,
}

/// The triangles of a `mesh` or `convex` collider, in the entity's own
/// space (where its model's vertices are drawn, before the entity's
/// transform). A host reads them from the entity's model and hands them
/// over with [`PhysicsSystem::set_collider_mesh`] (#729). The kernel's
/// plain triangles (#1617), so a made mesh's reach physics as the maker
/// left them, shared and never copied.
pub use flint_geometry::triangles::Triangles as ColliderMesh;

/// A grid of heights for a fixed heightfield collider
/// ([`PhysicsSystem::register_static_heightfield`], #1219): the terrain's.
/// Column 0 is at `origin` x, the last at `origin` x + `width`; row 0 at
/// `origin` z, the last at + `depth`; each height is world Y less `origin` y.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct StaticHeightfield {
    /// Samples along X.
    pub columns: usize,
    /// Samples along Z.
    pub rows: usize,
    /// Row by row: `heights[row * columns + column]`.
    pub heights: Vec<f32>,
    pub width: f32,
    pub depth: f32,
    /// Where column 0, row 0 at height 0 is in the world.
    pub origin: [f32; 3],
}

/// Entity-level raycast result
#[derive(Debug, Clone)]
pub struct EntityRaycastHit {
    pub entity_id: EntityId,
    pub distance: f32,
    pub point: [f32; 3],
    pub normal: [f32; 3],
}

/// Result of a collision-corrected character movement
#[derive(Debug, Clone)]
pub struct MoveCharacterResult {
    /// Corrected absolute position after collision resolution
    pub position: [f32; 3],
    /// Whether the character is touching ground after movement
    pub grounded: bool,
}

/// Collider shape dimensions for an entity
#[derive(Debug, Clone)]
pub enum ColliderExtents {
    Box {
        half_extents: [f32; 3],
    },
    Sphere {
        radius: f32,
    },
    Capsule {
        radius: f32,
        half_height: f32,
    },
    Cylinder {
        radius: f32,
        half_height: f32,
    },
    /// A `mesh` collider: the half extents of its triangles' box, centred
    /// where the box is (`centre`, in the body's frame)
    Mesh {
        half_extents: [f32; 3],
        centre: [f32; 3],
    },
    /// A `convex` collider's hull, as `Mesh`
    Convex {
        half_extents: [f32; 3],
        centre: [f32; 3],
    },
    /// A terrain's heightfield (#1219), as `Mesh`
    Heightfield {
        half_extents: [f32; 3],
        centre: [f32; 3],
    },
}

/// The physics simulation: initialized from the world when a scene is
/// entered, then stepped at the fixed rate ([`fixed_update`](Self::fixed_update)).
/// It keeps no events: each step pushes its collisions and triggers into the
/// bus the caller hands it, which the player owns (#727).
pub struct PhysicsSystem {
    pub(crate) physics_world: PhysicsWorld,
    pub(crate) sync: PhysicsSync,
    /// Fixed steps this frame will run (set by the frame loop) and the index
    /// of the step in progress, for even kinematic motion across the frame
    frame_steps: usize,
    step_in_frame: usize,
    /// Wall time since the last fixed step, in steps: `frame_steps` plus the
    /// accumulator remainder. Kinematic targets are interpolated over this
    /// span so each step moves an equal share of the scripted motion
    frame_span: f32,
    /// What scripts asked of bodies' motion since the last step (#1761)
    pushes: push::Pushes,
    /// Contacts the last step began, published after the next step's
    /// solve has met them (#1772, [`contact`])
    starting: Vec<contact::Starting>,
    /// The last step's time in Rapier and the steps taken since the scene
    /// came up, for the F3 Physics panel (#1770)
    last_step_ms: Option<f32>,
    steps_taken: u64,
    /// The dynamic bodies' poses as the last step began, for the frame to
    /// draw them between steps (#1683, [`between`])
    between: between::BetweenSteps,
    /// Dynamic bodies held still over ground that isn't in (#1975,
    /// [`held`]), by entity
    held: std::collections::BTreeMap<EntityId, held::Held>,
}

impl Default for PhysicsSystem {
    fn default() -> Self {
        Self::new()
    }
}

impl PhysicsSystem {
    pub fn new() -> Self {
        Self {
            physics_world: PhysicsWorld::new(),
            sync: PhysicsSync::new(),
            frame_steps: 1,
            step_in_frame: 0,
            frame_span: 1.0,
            pushes: push::Pushes::default(),
            starting: Vec::new(),
            last_step_ms: None,
            steps_taken: 0,
            between: between::BetweenSteps::default(),
            held: Default::default(),
        }
    }

    /// Announce how many fixed steps the coming frame will run, so scripted
    /// kinematic motion is spread evenly across them instead of landing on
    /// the first step (see `PhysicsSync::update_kinematic_bodies`). Callers
    /// that never announce get the old one-step-per-frame behaviour.
    pub fn begin_frame_steps(&mut self, steps: usize) {
        self.frame_steps = steps.max(1);
        self.frame_span = self.frame_steps as f32;
        self.step_in_frame = 0;
    }

    /// Like `begin_frame_steps`, from the clock's pending fixed time in steps
    /// (`GameClock::pending_fixed_ratio`): the whole number of steps runs this
    /// frame and the fraction is carried over. Kinematic bodies move
    /// `1 / ratio` of the way to the scripted pose per step, so their step
    /// velocity is the scripted wall-clock velocity whether a frame holds
    /// several steps or a step spans several frames. The body trails the
    /// scripted pose by the carried fraction (under one step); jointed
    /// children are written back against the body's pose, so the trail is
    /// invisible to the scene.
    pub fn begin_frame(&mut self, pending_ratio: f64) {
        let ratio = pending_ratio.max(0.0) as f32;
        self.frame_steps = (ratio.floor() as usize).max(1);
        self.frame_span = ratio.max(1.0);
        self.step_in_frame = 0;
    }

    /// Draw the dynamic bodies between steps (#1683): after a frame's
    /// steps, each body that moved in the last one is drawn `alpha` of the
    /// way from where that step began to where it ended (the clock's
    /// carried fraction, `GameClock::interpolation_alpha`), through the
    /// world's drawn offsets ([`FlintWorld::set_drawn_offsets`]). Its
    /// transform stays the stepped pose. The player's subsystem calls it
    /// at `Stage::View`, on every frame physics runs.
    pub fn draw_between_steps(&mut self, world: &mut FlintWorld, alpha: f64) {
        flint_core::scope!("physics::draw_between_steps");
        self.between
            .draw(&self.sync, &self.physics_world, world, alpha);
    }

    /// The share of a step the frame's bodies were last drawn at
    /// ([`draw_between_steps`](Self::draw_between_steps)); 1 (where the
    /// last step left them) before any. A camera that follows a body blends
    /// its own steps by it, so the body holds still in the shot: the
    /// vehicle's chase camera, the first-person eye.
    pub fn drawn_alpha(&self) -> f64 {
        self.between.alpha()
    }

    /// The collision layers colliders are read against: `default` and the
    /// project's (`[project.physics] layers`). Set before the scene's
    /// bodies are made ([`initialize`](Self::initialize)); a collider made
    /// earlier keeps the layer it was given. Kept by [`clear`](Self::clear).
    pub fn set_layers(&mut self, layers: CollisionLayers) {
        self.sync.layers = layers;
    }

    /// The layers in use, `default` first.
    /// A number that changes whenever a fixed collider comes, goes or
    /// turns sensor, and differs between any two worlds: a
    /// [`NavGrid`] bakes again when it does (#969).
    pub fn static_generation(&self) -> u64 {
        self.physics_world.static_generation()
    }

    pub fn layers(&self) -> &CollisionLayers {
        &self.sync.layers
    }

    /// The mask of some layers by name, for [`raycast_masked`](Self::raycast_masked)
    /// and [`move_character_masked`](Self::move_character_masked).
    pub fn layer_mask<S: AsRef<str>>(
        &self,
        names: &[S],
    ) -> std::result::Result<LayerMask, LayerError> {
        self.sync.layers.mask(names)
    }

    /// The model an entity's `mesh` or `convex` collider takes its
    /// triangles from, for each that wants some (see
    /// [`PhysicsSync::mesh_requests`]): ask before the models load.
    pub fn collider_mesh_requests(world: &FlintWorld) -> Vec<(EntityId, String)> {
        PhysicsSync::mesh_requests(world)
    }

    /// Hand over an entity's collider triangles. Before its body is made
    /// the body takes them; after (a procgen model that finished late, a
    /// mesh a game uploaded at runtime, #1222) its collider is made again
    /// from them at the next step.
    pub fn set_collider_mesh(&mut self, entity_id: EntityId, mesh: Arc<ColliderMesh>) {
        self.sync.set_mesh(entity_id, mesh);
    }

    /// Say an entity's collider triangles are coming (a procgen model still
    /// on the queue): until they do, its collider is a box of `size` with
    /// no warning, as a runtime mesh's is.
    pub fn expect_collider_mesh(&mut self, entity_id: EntityId) {
        self.sync.expect_mesh(entity_id);
    }

    /// The triangles last handed over for an entity's collider.
    pub fn collider_mesh_of(&self, entity_id: EntityId) -> Option<&Arc<ColliderMesh>> {
        self.sync.mesh_of(entity_id)
    }

    /// The entity a collider belongs to.
    pub fn entity_of_collider(&self, handle: ColliderHandle) -> Option<EntityId> {
        self.sync.entity_of(handle)
    }

    /// An entity's Rapier body, once a step's sync-in has made it.
    pub fn body_of(&self, entity_id: EntityId) -> Option<RigidBodyHandle> {
        self.sync.get_body_handle(entity_id)
    }

    /// An entity's Rapier collider, once a step's sync-in has made it.
    pub fn collider_of(&self, entity_id: EntityId) -> Option<ColliderHandle> {
        self.sync.collider_map.get(&entity_id).copied()
    }

    /// The world's gravity, metres a second a second (a character
    /// controller's fall, #1618).
    pub fn gravity(&self) -> Vector<Real> {
        self.physics_world.gravity
    }

    /// Set the world's gravity, metres a second a second (#1774): the
    /// project's `[project.physics] gravity`, a scene's `[physics] gravity`,
    /// a script's `set_gravity`. Every dynamic body is woken, since one at
    /// rest would otherwise sleep through a pull that turned sideways. A
    /// world [`clear`](Self::clear)ed for the next scene is Earth's again.
    pub fn set_gravity(&mut self, gravity: [f32; 3]) {
        let gravity = Vector::new(gravity[0], gravity[1], gravity[2]);
        if self.physics_world.gravity == gravity {
            return;
        }
        self.physics_world.gravity = gravity;
        for (_, body) in self.physics_world.rigid_body_set.iter_mut() {
            if body.is_dynamic() {
                body.wake_up(true);
            }
        }
    }

    /// A kinematic body its controller moves itself (first-person's player,
    /// #1618): the step no longer sets its next pose from its transform,
    /// which the controller writes a step behind the body. Until the next
    /// [`clear`](Self::clear), and whether or not its body is made yet.
    pub fn drive(&mut self, entity_id: EntityId) {
        self.sync.driven.insert(entity_id);
    }

    /// A dynamic body its package draws between steps itself, writing its
    /// transform each frame where the frame shows it (a game's skier, #2303):
    /// physics doesn't take that write for a move (#1650) and gives the body
    /// no drawn offset of its own (#1683). The step still writes its pose
    /// back, as for any dynamic body. The dynamic counterpart of
    /// [`drive`](Self::drive). Until the next [`clear`](Self::clear), and
    /// whether or not its body is made yet.
    pub fn draw_itself(&mut self, entity_id: EntityId) {
        self.sync.draw_themselves.insert(entity_id);
    }

    /// Rapier's bodies, to read.
    pub fn bodies(&self) -> &RigidBodySet {
        &self.physics_world.rigid_body_set
    }

    /// Rapier's bodies, to push (a force, an impulse, a velocity). Inside a
    /// fixed step's hook, what is applied here is integrated by that step
    /// ([`fixed_update_with`](Self::fixed_update_with)).
    pub fn bodies_mut(&mut self) -> &mut RigidBodySet {
        &mut self.physics_world.rigid_body_set
    }

    /// Rapier's colliders.
    pub fn colliders(&self) -> &ColliderSet {
        &self.physics_world.collider_set
    }

    /// Rapier's query pipeline (rays, shape casts): as of the last step,
    /// and of the colliders added since by whatever caught it up
    /// ([`catch_up_queries`](Self::catch_up_queries), #2269).
    pub fn queries(&self) -> &QueryPipeline {
        &self.physics_world.query_pipeline
    }

    /// The bodies to change beside the colliders and the queries to cast
    /// against, at once: what Rapier's `DynamicRayCastVehicleController::
    /// update_vehicle` takes (ADR 0137 section 3a).
    pub fn rapier_mut(&mut self) -> RapierSets<'_> {
        let w = &mut self.physics_world;
        RapierSets {
            bodies: &mut w.rigid_body_set,
            colliders: &w.collider_set,
            queries: &w.query_pipeline,
        }
    }

    /// Cast a ray and resolve the hit collider to an EntityId
    pub fn raycast(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        exclude_entity: Option<EntityId>,
    ) -> Option<EntityRaycastHit> {
        self.raycast_masked(origin, direction, max_distance, exclude_entity, None)
    }

    /// [`raycast`](Self::raycast) meeting only the colliders on a layer of
    /// `mask` (`None`: every collider). The colliders' own masks don't
    /// matter: a ray is on every layer.
    pub fn raycast_masked(
        &self,
        origin: [f32; 3],
        direction: [f32; 3],
        max_distance: f32,
        exclude_entity: Option<EntityId>,
        mask: Option<LayerMask>,
    ) -> Option<EntityRaycastHit> {
        let exclude_collider =
            exclude_entity.and_then(|eid| self.sync.collider_map.get(&eid).copied());

        let hit = self.physics_world.cast_ray(
            origin,
            direction,
            max_distance,
            exclude_collider,
            mask.map(LayerMask::query_groups),
        )?;

        let entity_id = self.sync.entity_of(hit.collider_handle)?;

        Some(EntityRaycastHit {
            entity_id,
            distance: hit.distance,
            point: hit.point,
            normal: hit.normal,
        })
    }

    /// Collision-corrected kinematic character movement using Rapier's shape-sweep.
    /// Scripts pass the desired movement delta; the engine resolves collisions and
    /// returns the corrected absolute position plus grounded status.
    /// It meets what its own collider meets (`collider.layer` and `mask`).
    pub fn move_character_shape(
        &self,
        entity_id: EntityId,
        current_pos: [f32; 3],
        desired_delta: [f32; 3],
        dt: f32,
    ) -> Option<MoveCharacterResult> {
        self.move_character_masked(entity_id, current_pos, desired_delta, dt, None)
    }

    /// [`move_character_shape`](Self::move_character_shape) meeting the
    /// colliders on a layer of `mask` (whose own masks hold the
    /// character's layer) instead of its collider's mask. `None` is its
    /// collider's mask.
    pub fn move_character_masked(
        &self,
        entity_id: EntityId,
        current_pos: [f32; 3],
        desired_delta: [f32; 3],
        dt: f32,
        mask: Option<LayerMask>,
    ) -> Option<MoveCharacterResult> {
        let collider_handle = *self.sync.collider_map.get(&entity_id)?;
        let body_handle = *self.sync.body_map.get(&entity_id)?;

        let collider = self.physics_world.collider_set.get(collider_handle)?;
        let shape = collider.shape();
        let own = collider.collision_groups();
        let groups = match mask {
            Some(mask) => InteractionGroups::new(own.memberships, mask.group()),
            None => own,
        };

        // Build isometry from the ECS position (freshest data from scripts)
        let position = Isometry::translation(current_pos[0], current_pos[1], current_pos[2]);

        // Lightweight config struct — no snap/autostep so scripts own their physics feel
        let controller = KinematicCharacterController {
            offset: CharacterLength::Absolute(0.01),
            snap_to_ground: None,
            autostep: None,
            ..KinematicCharacterController::default()
        };

        let desired = vector![desired_delta[0], desired_delta[1], desired_delta[2]];

        let corrected = controller.move_shape(
            dt,
            &self.physics_world.rigid_body_set,
            &self.physics_world.collider_set,
            &self.physics_world.query_pipeline,
            shape,
            &position,
            desired,
            QueryFilter::default()
                .exclude_rigid_body(body_handle)
                .exclude_sensors()
                .groups(groups),
            |_| {},
        );

        let resolved = [
            current_pos[0] + corrected.translation.x,
            current_pos[1] + corrected.translation.y,
            current_pos[2] + corrected.translation.z,
        ];

        Some(MoveCharacterResult {
            position: resolved,
            grounded: corrected.grounded,
        })
    }

    /// Current joint coordinate of an entity's joint (hinge degrees or
    /// prismatic metres), or `None` when it has no hinge/prismatic joint.
    pub fn joint_position(&self, entity_id: EntityId) -> Option<f32> {
        self.sync.joint_position(entity_id, &self.physics_world)
    }

    /// Number of live impulse joints (diagnostics)
    pub fn joint_count(&self) -> usize {
        self.physics_world.impulse_joint_count()
    }

    /// Query an entity's collider shape dimensions.
    pub fn get_entity_collider_extents(&self, entity_id: EntityId) -> Option<ColliderExtents> {
        let collider_handle = *self.sync.collider_map.get(&entity_id)?;
        let collider = self.physics_world.collider_set.get(collider_handle)?;
        let shape = collider.shape();

        if let Some(cuboid) = shape.as_cuboid() {
            let he = cuboid.half_extents;
            Some(ColliderExtents::Box {
                half_extents: [he.x, he.y, he.z],
            })
        } else if let Some(ball) = shape.as_ball() {
            Some(ColliderExtents::Sphere {
                radius: ball.radius,
            })
        } else if let Some(capsule) = shape.as_capsule() {
            Some(ColliderExtents::Capsule {
                radius: capsule.radius,
                half_height: capsule.half_height(),
            })
        } else if let Some(cyl) = shape.as_cylinder() {
            Some(ColliderExtents::Cylinder {
                radius: cyl.radius,
                half_height: cyl.half_height,
            })
        } else {
            let aabb = shape.compute_local_aabb();
            let (half, centre) = (aabb.half_extents(), aabb.center());
            let half_extents = [half.x, half.y, half.z];
            let centre = [centre.x, centre.y, centre.z];
            if shape.as_trimesh().is_some() {
                Some(ColliderExtents::Mesh {
                    half_extents,
                    centre,
                })
            } else if shape.as_heightfield().is_some() {
                // A heightfield is centred on its collider, which sits away
                // from its body (`register_static_heightfield`)
                let placed = collider.position_wrt_parent().copied().unwrap_or_default();
                let c = placed * aabb.center();
                Some(ColliderExtents::Heightfield {
                    half_extents,
                    centre: [c.x, c.y, c.z],
                })
            } else if shape.as_convex_polyhedron().is_some() {
                Some(ColliderExtents::Convex {
                    half_extents,
                    centre,
                })
            } else {
                None
            }
        }
    }

    /// Query all entities whose colliders overlap an axis-aligned rectangle in the XY plane.
    pub fn overlap_rect(&self, x: f32, y: f32, w: f32, h: f32) -> Vec<EntityId> {
        let shape = rapier3d::prelude::Cuboid::new(vector![w * 0.5, h * 0.5, 1000.0]);
        let shape_pos = Isometry::translation(x + w * 0.5, y + h * 0.5, 0.0);

        let mut result = Vec::new();
        self.physics_world.query_pipeline.intersections_with_shape(
            &self.physics_world.rigid_body_set,
            &self.physics_world.collider_set,
            &shape_pos,
            &shape,
            QueryFilter::default(),
            |handle| {
                if let Some(eid) = self.sync.entity_of(handle) {
                    result.push(eid);
                }
                true // continue searching
            },
        );
        result
    }

    /// Cast a 2D ray in the XY plane (Z=0) and return the first hit.
    pub fn raycast_2d(
        &self,
        ox: f32,
        oy: f32,
        dx: f32,
        dy: f32,
        max_distance: f32,
        exclude_entity: Option<EntityId>,
    ) -> Option<EntityRaycastHit> {
        // Normalize direction for the 3D ray
        let len = (dx * dx + dy * dy).sqrt();
        if len < 1e-8 {
            return None;
        }
        self.raycast(
            [ox, oy, 0.0],
            [dx / len, dy / len, 0.0],
            max_distance,
            exclude_entity,
        )
    }

    /// Set linear velocity on a 2D body (Z velocity = 0).
    pub fn set_velocity_2d(&mut self, entity_id: EntityId, vx: f32, vy: f32) {
        if let Some(body_handle) = self.sync.body_map.get(&entity_id) {
            if let Some(body) = self.physics_world.get_rigid_body_mut(*body_handle) {
                body.set_linvel(vector![vx, vy, 0.0], true);
            }
        }
    }

    /// Push a body at the next step (#1761): an impulse, a turning
    /// impulse, a velocity or a spin ([`Push`], world space, SI). It waits
    /// for the step's sync-in, after the bodies that step makes, so a body
    /// spawned this frame takes it; pushes apply in the order asked.
    pub fn push(&mut self, entity_id: EntityId, push: Push) {
        self.pushes.push(entity_id, push);
    }

    /// A body's linear velocity in m/s, world space, as of the last step:
    /// the solver's for a dynamic body, the move's for a kinematic one, 0
    /// for a fixed one. `None` for an entity with no body.
    pub fn velocity(&self, entity_id: EntityId) -> Option<[f32; 3]> {
        let body = self.body(entity_id)?;
        let v = body.linvel();
        Some([v.x, v.y, v.z])
    }

    /// A body's angular velocity in radians a second, world space, as of
    /// the last step. `None` for an entity with no body.
    pub fn angular_velocity(&self, entity_id: EntityId) -> Option<[f32; 3]> {
        let body = self.body(entity_id)?;
        let w = body.angvel();
        Some([w.x, w.y, w.z])
    }

    fn body(&self, entity_id: EntityId) -> Option<&RigidBody> {
        let handle = self.sync.body_map.get(&entity_id)?;
        self.physics_world.get_rigid_body(*handle)
    }

    /// Get linear velocity of a 2D body.
    pub fn get_velocity_2d(&self, entity_id: EntityId) -> Option<[f32; 2]> {
        let body_handle = self.sync.body_map.get(&entity_id)?;
        let body = self.physics_world.get_rigid_body(*body_handle)?;
        let vel = body.linvel();
        Some([vel.x, vel.y])
    }

    /// A dynamic body's linear velocity in m/s, what the solver moved it
    /// with. `None` for a kinematic or fixed body, or an entity with none:
    /// those move by their transforms, which a reader differences itself.
    /// The ocean package's contact foam takes it (#749, its `[with.physics]`
    /// part since #1741).
    pub fn dynamic_velocity(&self, entity_id: EntityId) -> Option<[f32; 3]> {
        let body_handle = self.sync.body_map.get(&entity_id)?;
        let body = self.physics_world.get_rigid_body(*body_handle)?;
        if !body.is_dynamic() {
            return None;
        }
        let vel = body.linvel();
        Some([vel.x, vel.y, vel.z])
    }

    /// Sync specific new entities to Rapier (for chunk loading).
    pub fn sync_new_entities(&mut self, world: &mut FlintWorld, _entity_ids: &[EntityId]) {
        // sync_to_rapier already skips already-synced entities, so we can just re-run it
        self.sync.sync_to_rapier(world, &mut self.physics_world);
        // A chunk's ground is under a ray before the next step (#2269)
        self.physics_world.catch_up_queries();
    }

    /// Bring the query pipeline up to the colliders added, reshaped and
    /// removed since the last step (#2269), so a ray before the next step
    /// meets them: Rapier updates it only inside a step. The subsystem
    /// calls it after the frame's surfaces and meshes come in, a scene's
    /// entry and a chunk's load do too. Nothing changed: two length
    /// checks. Returns whether it did anything.
    pub fn catch_up_queries(&mut self) -> bool {
        self.physics_world.catch_up_queries()
    }

    /// Remove a single entity from the physics world (for chunk unloading).
    pub fn remove_entity(&mut self, entity_id: EntityId) {
        // Remove rigid body (which also removes attached colliders and joints in Rapier)
        if let Some(body_handle) = self.sync.body_map.remove(&entity_id) {
            self.sync
                .forget_joints_of_body(body_handle, &self.physics_world);
            self.physics_world.remove_rigid_body(body_handle);
        } else if let Some(joint_handle) = self.sync.joint_map.remove(&entity_id) {
            self.physics_world.remove_impulse_joint(joint_handle);
            self.sync.joint_cache.remove(&entity_id);
        }
        // Remove standalone collider if any (one on the body went with it;
        // removing its handle again is a no-op)
        if let Some(collider_handle) = self.sync.remove_collider(entity_id) {
            self.physics_world.remove_collider(collider_handle);
        }
        self.sync.meshes.remove(&entity_id);
        self.between.forget(entity_id);
        self.held.remove(&entity_id);
        self.sync.carried.remove(&entity_id);
        self.sync.bodies_seen.remove(&entity_id);
        self.sync.synced_entities.remove(&entity_id);
        self.sync.unfile_body(entity_id);
        // Still holding a rigidbody, it is made again at the next sync,
        // as when every sync walked every body (#1839)
        self.sync.recheck.insert(entity_id);
    }

    /// Reset all physics state for a scene transition.
    /// Replaces the world and clears the sync maps (the driven bodies
    /// among them). Events are
    /// the caller's bus's, and stay there.
    pub fn clear(&mut self) {
        self.physics_world = PhysicsWorld::new();
        self.sync.clear();
        self.pushes.clear();
        self.starting.clear();
        self.last_step_ms = None;
        self.steps_taken = 0;
        self.between.clear();
        self.held.clear();
    }

    /// Register a static trimesh collider for the surface of a solid (a
    /// spline's swept road or wall), its triangles wound counter-clockwise
    /// seen from outside, as a `mesh` collider's are (#1767): met from
    /// outside alone, and a contact's normal held to what the neighbouring
    /// faces allow, so a car on a flat road isn't stopped by the edge
    /// between two of its triangles (#1674).
    pub fn register_static_solid(
        &mut self,
        entity_id: EntityId,
        vertices: Vec<[f32; 3]>,
        indices: Vec<[u32; 3]>,
        friction: f32,
        restitution: f32,
    ) {
        self.sync.register_static_solid(
            entity_id,
            &mut self.physics_world,
            vertices,
            indices,
            friction,
            restitution,
        );
    }

    /// Register a static trimesh collider from raw geometry, met from both
    /// sides. What slides over it can catch on its inner edges, so the
    /// surface of a solid is better off
    /// [`register_static_solid`](Self::register_static_solid).
    pub fn register_static_trimesh(
        &mut self,
        entity_id: EntityId,
        vertices: Vec<[f32; 3]>,
        indices: Vec<[u32; 3]>,
        friction: f32,
        restitution: f32,
    ) {
        self.sync.register_static_trimesh(
            entity_id,
            &mut self.physics_world,
            vertices,
            indices,
            friction,
            restitution,
        );
    }

    /// [`register_static_heightfield`](Self::register_static_heightfield)
    /// with its shape made already (#1889: [`sync::heightfield_shape`] on a
    /// streamed tile's worker): only its body and collider are added.
    pub fn register_static_heightfield_shape(
        &mut self,
        entity_id: EntityId,
        shape: rapier3d::prelude::SharedShape,
        size: [f32; 2],
        origin: [f32; 3],
        friction: f32,
        restitution: f32,
    ) {
        self.sync.register_static_heightfield_shape(
            entity_id,
            &mut self.physics_world,
            shape,
            size,
            origin,
            friction,
            restitution,
        );
    }

    /// Register a fixed heightfield collider (#1219): a terrain's. It takes
    /// its entity's `collider` layer at the next sync, as a trimesh does.
    pub fn register_static_heightfield(
        &mut self,
        entity_id: EntityId,
        field: &StaticHeightfield,
        friction: f32,
        restitution: f32,
    ) {
        self.sync.register_static_heightfield(
            entity_id,
            &mut self.physics_world,
            field,
            friction,
            restitution,
        );
    }
}

impl PhysicsSystem {
    /// Read the scene's bodies, colliders and joints when a scene is
    /// entered.
    pub fn initialize(&mut self, world: &mut FlintWorld) -> Result<()> {
        flint_core::scope!("physics::initialize");
        // Initial sync of all entities with physics components, then joints
        self.sync.sync_to_rapier(world, &mut self.physics_world);
        self.sync.sync_joints(world, &mut self.physics_world);
        // A ray in the first frame's scripts meets the scene, before any
        // step has run (#2269)
        self.physics_world.catch_up_queries();

        Ok(())
    }

    /// One fixed step of `dt` seconds: new bodies and joints in, kinematic
    /// poses and joint targets from the world, the step, then this step's
    /// collisions and triggers pushed onto `events` and dynamic bodies'
    /// poses written back to the world.
    pub fn fixed_update(
        &mut self,
        world: &mut FlintWorld,
        dt: f64,
        events: &mut EventBus,
    ) -> Result<()> {
        self.fixed_update_with(world, dt, events, |_, _, _| {})
    }

    /// [`fixed_update`](Self::fixed_update) with `between` run inside the
    /// step, after the sync-in (new bodies have their handles, kinematic
    /// poses and joint targets are in) and before Rapier's step, which
    /// integrates what it applied (ADR 0137 section 3a, #1551). Rapier's
    /// query pipeline still shows the last step's colliders there (and any
    /// caught up since, #2269), not this sync's new bodies, which is
    /// what a raycast vehicle casts its wheels against. `between` is lent
    /// the system, the world and the bus.
    pub fn fixed_update_with(
        &mut self,
        world: &mut FlintWorld,
        dt: f64,
        events: &mut EventBus,
        between: impl FnOnce(&mut PhysicsSystem, &mut FlintWorld, &mut EventBus),
    ) -> Result<()> {
        flint_core::scope!("physics::fixed_update");
        self.sync_in(world);
        between(self, world, events);
        self.step_and_publish(world, dt, events);
        Ok(())
    }

    /// [`fixed_update_with`](Self::fixed_update_with) for physics' state in
    /// the run's resources (ADR 0138 decision 1, #1616): `between` is lent
    /// the resources, physics among them ([`of_mut`]), so a package's
    /// fixed step finds it by type where it found a `FixedCtx::physics`.
    /// Nothing is stepped when the resources hold no physics.
    pub fn fixed_update_in(
        resources: &mut Resources,
        world: &mut FlintWorld,
        dt: f64,
        events: &mut EventBus,
        between: impl FnOnce(&mut Resources, &mut FlintWorld, &mut EventBus),
    ) -> Result<()> {
        flint_core::scope!("physics::fixed_update");
        let Some(physics) = of_mut(resources) else {
            return Ok(());
        };
        physics.sync_in(world);
        between(resources, world, events);
        if let Some(physics) = of_mut(resources) {
            physics.step_and_publish(world, dt, events);
        }
        Ok(())
    }

    /// A step's first half: new bodies and joints in, then kinematic poses,
    /// colliders and joint targets from the world (`StepStage::SyncIn`,
    /// #1617).
    pub fn sync_in(&mut self, world: &mut FlintWorld) {
        {
            flint_core::scope!("physics::sync_in");
            // What a script despawned since the last step (#2347): its
            // bodies, colliders and joints go before anything else reads
            // them, so nothing collides with a body whose entity is gone
            for id in self.sync.despawned(world) {
                self.remove_entity(id);
            }
            // Sync any new entities to Rapier, then any joints whose bodies now exist
            self.sync.sync_to_rapier(world, &mut self.physics_world);
            self.sync.sync_joints(world, &mut self.physics_world);

            // Body types, masses, dampings and gravity scales a script
            // changed (#1773), before the kinematic poses read the types
            self.sync.update_bodies(world, &mut self.physics_world);

            // Update kinematic bodies from ECS transforms (e.g., animated doors),
            // moving them an even share of the frame's motion per step
            self.sync.update_kinematic_bodies(
                world,
                &mut self.physics_world,
                self.step_in_frame,
                self.frame_span,
            );
            self.step_in_frame += 1;

            // Sensor flags (dead enemies become non-solid), layers, masks
            // and scales a script changed (#1221)
            self.sync.update_colliders(world, &mut self.physics_world);

            // Push script-written joint targets / limits into Rapier
            self.sync
                .update_joint_targets(world, &mut self.physics_world);

            // What scripts asked of bodies' motion (#1761), onto the
            // bodies this step has, new ones among them
            if !self.pushes.is_empty() {
                self.pushes
                    .apply(&self.sync.body_map, &mut self.physics_world);
            }
        }
    }

    /// A step's second half: Rapier's step, this step's collisions and
    /// triggers onto `events`, then dynamic poses back to the world
    /// (`StepStage::Integrate`, #1617).
    pub fn step_and_publish(&mut self, world: &mut FlintWorld, dt: f64, events: &mut EventBus) {
        // The contacts the last step began are measured by this step's
        // solve (#1772)
        let collector = &self.physics_world.event_handler;
        if !self.starting.is_empty() {
            collector.expect(self.starting.iter().map(|s| (s.h1, s.h2)));
        }

        // Where the dynamic bodies begin the step, after every move made by
        // hand before it (a `vehicle_place`, a push): the frame draws them
        // between this and where the step leaves them (#1683)
        self.between
            .note_step_start(&self.sync, &self.physics_world);

        // Step physics
        {
            flint_core::scope!("physics::step", self.physics_world.rigid_body_set.len());
            let began = web_time::Instant::now();
            self.physics_world.step(dt as f32);
            self.last_step_ms = Some(began.elapsed().as_secs_f32() * 1000.0);
            self.steps_taken += 1;
        }

        // Those contacts, where and how hard from the solve's impulses
        if !self.starting.is_empty() {
            let met = self.physics_world.event_handler.take();
            for (start, met) in std::mem::take(&mut self.starting).into_iter().zip(met) {
                events.push(GameEvent::CollisionStarted {
                    entity_a: start.entity_a,
                    entity_b: start.entity_b,
                    contact: met.or(start.predicted),
                });
            }
        }

        // This step's collisions and triggers, onto the caller's bus
        for event in self.physics_world.drain_collision_events() {
            match event {
                rapier3d::prelude::CollisionEvent::Started(h1, h2, flags) => {
                    // Map collider handles back to entity IDs
                    let e1 = self.sync.entity_of(h1);
                    let e2 = self.sync.entity_of(h2);
                    if let (Some(a), Some(b)) = (e1, e2) {
                        if flags.contains(CollisionEventFlags::SENSOR) {
                            // Determine which is the sensor (trigger) and which is the entity
                            let a_is_sensor = self
                                .physics_world
                                .collider_set
                                .get(h1)
                                .map(|c| c.is_sensor())
                                .unwrap_or(false);
                            let (trigger, entity) = if a_is_sensor { (a, b) } else { (b, a) };
                            events.push(GameEvent::TriggerEntered { entity, trigger });
                        } else {
                            // Raised by the collision pass that ends the
                            // step, before any solve has pushed the two
                            // apart: published after the next step's
                            // (#1772)
                            let world = &self.physics_world;
                            let predicted = world
                                .narrow_phase
                                .contact_pair(h1, h2)
                                .and_then(|pair| contact::measure(pair, &world.collider_set, h1));
                            self.starting.push(contact::Starting {
                                h1,
                                h2,
                                entity_a: a,
                                entity_b: b,
                                predicted,
                            });
                        }
                    }
                }
                rapier3d::prelude::CollisionEvent::Stopped(h1, h2, flags) => {
                    let e1 = self.sync.entity_of(h1);
                    let e2 = self.sync.entity_of(h2);
                    if let (Some(a), Some(b)) = (e1, e2) {
                        if flags.contains(CollisionEventFlags::SENSOR) {
                            let a_is_sensor = self
                                .physics_world
                                .collider_set
                                .get(h1)
                                .map(|c| c.is_sensor())
                                .unwrap_or(false);
                            let (trigger, entity) = if a_is_sensor { (a, b) } else { (b, a) };
                            events.push(GameEvent::TriggerExited { entity, trigger });
                        } else {
                            events.push(GameEvent::CollisionEnded {
                                entity_a: a,
                                entity_b: b,
                            });
                        }
                    }
                }
            }
        }

        // Sync transforms back from Rapier for dynamic bodies
        flint_core::scope!("physics::sync_out");
        self.sync
            .project_kinematic_joints(&mut self.physics_world, dt as f32);
        self.sync.sync_from_rapier(world, &self.physics_world);
    }

    /// A fixed step for a test that reads no contacts.
    #[cfg(test)]
    pub(crate) fn step(&mut self, world: &mut FlintWorld, dt: f64) {
        self.fixed_update(world, dt, &mut EventBus::new()).unwrap();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Helper: create a FlintWorld entity with transform, rigidbody, and collider
    fn spawn_physics_entity(
        world: &mut FlintWorld,
        name: &str,
        pos: [f64; 3],
        body_type: &str,
        shape: &str,
        size: [f64; 3],
        is_sensor: bool,
        mode_2d: bool,
    ) -> EntityId {
        let id = world.spawn(name).unwrap();

        let transform_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "position".into(),
                toml::Value::Array(vec![
                    toml::Value::Float(pos[0]),
                    toml::Value::Float(pos[1]),
                    toml::Value::Float(pos[2]),
                ]),
            );
            t
        });
        world
            .set_component(id, "transform", transform_data)
            .unwrap();

        let rb_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert("body_type".into(), toml::Value::String(body_type.into()));
            t.insert("mode_2d".into(), toml::Value::Boolean(mode_2d));
            t
        });
        world.set_component(id, "rigidbody", rb_data).unwrap();

        let col_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert("shape".into(), toml::Value::String(shape.into()));
            t.insert(
                "size".into(),
                toml::Value::Array(vec![
                    toml::Value::Float(size[0]),
                    toml::Value::Float(size[1]),
                    toml::Value::Float(size[2]),
                ]),
            );
            t.insert("is_sensor".into(), toml::Value::Boolean(is_sensor));
            t
        });
        world.set_component(id, "collider", col_data).unwrap();

        id
    }

    #[test]
    fn test_sensor_emits_trigger_not_collision() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        // Dynamic ball that will fall into a sensor
        let _ball = spawn_physics_entity(
            &mut world,
            "ball",
            [0.0, 3.0, 0.0],
            "dynamic",
            "sphere",
            [1.0, 1.0, 1.0],
            false,
            false,
        );

        // Static sensor volume at origin
        let _sensor = spawn_physics_entity(
            &mut world,
            "sensor",
            [0.0, 0.0, 0.0],
            "static",
            "box",
            [4.0, 4.0, 4.0],
            true,
            false,
        );

        sys.initialize(&mut world).unwrap();

        // Step physics until ball falls into sensor
        let mut bus = EventBus::new();
        for _ in 0..120 {
            sys.fixed_update(&mut world, 1.0 / 60.0, &mut bus).unwrap();
        }

        let events = bus.drain();
        let has_trigger = events
            .iter()
            .any(|e| matches!(e, GameEvent::TriggerEntered { .. }));
        let has_collision = events
            .iter()
            .any(|e| matches!(e, GameEvent::CollisionStarted { .. }));

        assert!(has_trigger, "Sensor collision should emit TriggerEntered");
        assert!(
            !has_collision,
            "Sensor collision should NOT emit CollisionStarted"
        );
    }

    #[test]
    fn test_solid_emits_collision_not_trigger() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        // Dynamic ball
        spawn_physics_entity(
            &mut world,
            "ball",
            [0.0, 3.0, 0.0],
            "dynamic",
            "sphere",
            [1.0, 1.0, 1.0],
            false,
            false,
        );

        // Static solid floor
        spawn_physics_entity(
            &mut world,
            "floor",
            [0.0, 0.0, 0.0],
            "static",
            "box",
            [10.0, 0.5, 10.0],
            false,
            false,
        );

        sys.initialize(&mut world).unwrap();

        let mut bus = EventBus::new();
        for _ in 0..120 {
            sys.fixed_update(&mut world, 1.0 / 60.0, &mut bus).unwrap();
        }

        let events = bus.drain();
        let has_collision = events
            .iter()
            .any(|e| matches!(e, GameEvent::CollisionStarted { .. }));
        let has_trigger = events
            .iter()
            .any(|e| matches!(e, GameEvent::TriggerEntered { .. }));

        assert!(
            has_collision,
            "Solid collision should emit CollisionStarted"
        );
        assert!(
            !has_trigger,
            "Solid collision should NOT emit TriggerEntered"
        );
    }

    #[test]
    fn test_mode_2d_locks_z_to_zero() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        // Dynamic body with mode_2d at Z=5 (should be forced to 0)
        let id = spawn_physics_entity(
            &mut world,
            "player",
            [0.0, 5.0, 5.0],
            "dynamic",
            "box",
            [1.0, 1.0, 1.0],
            false,
            true,
        );

        sys.initialize(&mut world).unwrap();

        // Step and sync back
        for _ in 0..10 {
            sys.step(&mut world, 1.0 / 60.0);
        }

        let transform = world.get_transform(id).unwrap();
        assert!(
            transform.position.z.abs() < 0.001,
            "mode_2d should zero out Z, got {}",
            transform.position.z
        );
    }

    #[test]
    fn test_sprite_shape_reads_dimensions() {
        let mut world = FlintWorld::new();

        let id = world.spawn("sprite_entity").unwrap();

        let transform_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert(
                "position".into(),
                toml::Value::Array(vec![
                    toml::Value::Float(0.0),
                    toml::Value::Float(0.0),
                    toml::Value::Float(0.0),
                ]),
            );
            t
        });
        world
            .set_component(id, "transform", transform_data)
            .unwrap();

        // Sprite with specific dimensions
        let sprite_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert("width".into(), toml::Value::Float(2.0));
            t.insert("height".into(), toml::Value::Float(3.0));
            t
        });
        world.set_component(id, "sprite", sprite_data).unwrap();

        let rb_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert("body_type".into(), toml::Value::String("static".into()));
            t
        });
        world.set_component(id, "rigidbody", rb_data).unwrap();

        let col_data = toml::Value::Table({
            let mut t = toml::map::Map::new();
            t.insert("shape".into(), toml::Value::String("sprite".into()));
            t
        });
        world.set_component(id, "collider", col_data).unwrap();

        let mut physics = PhysicsWorld::new();
        let mut sync = PhysicsSync::new();
        sync.sync_to_rapier(&world, &mut physics);

        // Check collider extents match sprite dimensions
        let col_handle = *sync.collider_map.get(&id).unwrap();
        let collider = physics.collider_set.get(col_handle).unwrap();
        let cuboid = collider.shape().as_cuboid().expect("Should be a cuboid");
        let he = cuboid.half_extents;

        assert!(
            (he.x - 1.0).abs() < 0.01,
            "Half-width should be 1.0, got {}",
            he.x
        );
        assert!(
            (he.y - 1.5).abs() < 0.01,
            "Half-height should be 1.5, got {}",
            he.y
        );
        assert!(
            (he.z - 0.1).abs() < 0.01,
            "Half-depth should be 0.1, got {}",
            he.z
        );
    }

    #[test]
    fn test_overlap_rect() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        // Entity inside the query rect
        let inside = spawn_physics_entity(
            &mut world,
            "inside",
            [1.0, 1.0, 0.0],
            "static",
            "box",
            [0.5, 0.5, 0.5],
            false,
            true,
        );

        // Entity outside the query rect
        let outside = spawn_physics_entity(
            &mut world,
            "outside",
            [10.0, 10.0, 0.0],
            "static",
            "box",
            [0.5, 0.5, 0.5],
            false,
            true,
        );

        sys.initialize(&mut world).unwrap();
        // Need to step once so query pipeline is updated
        sys.step(&mut world, 1.0 / 60.0);

        let results = sys.overlap_rect(0.0, 0.0, 3.0, 3.0);
        assert!(
            results.contains(&inside),
            "Should find entity at (1,1) in rect (0,0)-(3,3)"
        );
        assert!(
            !results.contains(&outside),
            "Should NOT find entity at (10,10) in rect (0,0)-(3,3)"
        );
    }

    #[test]
    fn test_raycast_2d() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        // Target at x=5, y=0
        let target = spawn_physics_entity(
            &mut world,
            "target",
            [5.0, 0.0, 0.0],
            "static",
            "box",
            [1.0, 1.0, 1.0],
            false,
            true,
        );

        sys.initialize(&mut world).unwrap();
        sys.step(&mut world, 1.0 / 60.0);

        // Cast ray from origin rightward
        let hit = sys.raycast_2d(0.0, 0.0, 1.0, 0.0, 20.0, None);
        assert!(hit.is_some(), "Raycast should hit the target");
        let hit = hit.unwrap();
        assert_eq!(hit.entity_id, target);
        assert!(hit.distance > 0.0 && hit.distance < 6.0);
    }

    #[test]
    fn test_set_get_velocity_2d() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();

        let id = spawn_physics_entity(
            &mut world,
            "mover",
            [0.0, 0.0, 0.0],
            "dynamic",
            "box",
            [1.0, 1.0, 1.0],
            false,
            true,
        );

        sys.initialize(&mut world).unwrap();

        // Set velocity
        sys.set_velocity_2d(id, 3.0, 7.0);

        // Get it back
        let vel = sys.get_velocity_2d(id);
        assert!(vel.is_some(), "Should be able to read velocity back");
        let vel = vel.unwrap();
        assert!(
            (vel[0] - 3.0).abs() < 0.01,
            "vx should be 3.0, got {}",
            vel[0]
        );
        assert!(
            (vel[1] - 7.0).abs() < 0.01,
            "vy should be 7.0, got {}",
            vel[1]
        );
    }

    // ------------------------------------------------------------------
    // Typed reads (ADR 0115 decision 5, #685): each of the ticket's cases
    // ------------------------------------------------------------------

    fn spawn_from_toml(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
        let id = world.spawn(name).unwrap();
        let table: toml::Table = toml::from_str(text).unwrap();
        for (component, data) in table {
            world.set_component(id, &component, data).unwrap();
        }
        id
    }

    #[test]
    fn an_unknown_body_type_warns_with_the_entity_and_the_allowed_values() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        let id = spawn_from_toml(
            &mut world,
            "crate",
            "[transform]\nposition = [0, 5, 0]\n[rigidbody]\nbody_type = \"dynamc\"\n\
             [collider]\nshape = \"box\"",
        );
        sys.initialize(&mut world).unwrap();
        for _ in 0..30 {
            sys.step(&mut world, 1.0 / 60.0);
        }

        let said = world.read_reports().snapshot();
        assert_eq!(said.len(), 1, "once, however many steps run: {said:?}");
        assert_eq!(
            said[0].one_line(),
            "error[bad-enum-value] entity 'crate' rigidbody.body_type: \"dynamc\" is not a \
             value of `body_type` (did you mean `dynamic`? allowed values: static, dynamic, \
             kinematic, kinematic_position, kinematic_velocity; the default \"static\" is used)"
        );
        // It still falls back to a static body, as it always did
        let y = world.get_transform(id).unwrap().position.y;
        assert_eq!(y, 5.0, "a static body does not fall");
    }

    #[test]
    fn an_unknown_shape_and_joint_type_warn() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        spawn_from_toml(
            &mut world,
            "anchor",
            "[transform]\nposition = [0, 0, 0]\n[rigidbody]\nbody_type = \"static\"",
        );
        spawn_from_toml(
            &mut world,
            "arm",
            "[transform]\nposition = [0, 1, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
             [collider]\nshape = \"spere\"\nfriction = \"slippy\"\n\
             [joint]\ntype = \"hing\"\nparent = \"anchor\"\nlimits = [10]",
        );
        sys.initialize(&mut world).unwrap();
        sys.step(&mut world, 1.0 / 60.0);
        sys.step(&mut world, 1.0 / 60.0);

        let said = world.read_reports().snapshot();
        let lines: Vec<String> = said.iter().map(|d| d.to_string()).collect();
        assert_eq!(
            lines,
            [
                "error[bad-enum-value] entity 'arm' collider.shape: \"spere\" is not a value of \
                 `shape`",
                "error[bad-type] entity 'arm' collider.friction: expected a number, got string \
                 \"slippy\"",
                "error[bad-enum-value] entity 'arm' joint.type: \"hing\" is not a value of `type`",
                "error[bad-type] entity 'arm' joint.limits: expected 2 numbers, [min, max], got \
                 [10]",
            ]
        );
        assert_eq!(
            said[0].hint.as_deref(),
            Some(
                "did you mean `sphere`? allowed values: box, sphere, capsule, cylinder, sprite, \
                 mesh, convex; the default \"box\" is used"
            )
        );
    }

    #[test]
    fn a_collider_without_a_rigidbody_warns_once() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        spawn_from_toml(
            &mut world,
            "wall",
            "[transform]\nposition = [0, 0, 0]\n[collider]\nshape = \"box\"",
        );
        spawn_from_toml(
            &mut world,
            "floor",
            "[rigidbody]\nbody_type = \"static\"\n[collider]\nshape = \"box\"",
        );
        sys.initialize(&mut world).unwrap();
        assert!(
            world.read_reports().is_empty(),
            "the first pass waits: a script may add the rigidbody a step later"
        );
        for _ in 0..10 {
            sys.step(&mut world, 1.0 / 60.0);
        }
        let said = world.read_reports().snapshot();
        assert_eq!(said.len(), 1, "{said:?}");
        assert_eq!(
            said[0].one_line(),
            "warning[needs-component] entity 'wall' component 'collider': a collider with no \
             rigidbody collides with nothing (add a `rigidbody` to the entity, `body_type = \
             \"static\"` for scenery, or remove the collider)"
        );
    }

    #[test]
    fn a_rigidbody_added_a_step_after_its_collider_is_not_reported() {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        let id = spawn_from_toml(&mut world, "late", "[collider]\nshape = \"box\"");
        sys.initialize(&mut world).unwrap();
        let body: toml::Value = toml::from_str("body_type = \"static\"").unwrap();
        world.set_component(id, "rigidbody", body).unwrap();
        for _ in 0..5 {
            sys.step(&mut world, 1.0 / 60.0);
        }
        assert!(world.read_reports().is_empty());
        assert!(sys.sync.get_body_handle(id).is_some());
    }
}
