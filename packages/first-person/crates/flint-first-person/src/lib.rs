//! The first-person package (ADR 0138 decision 4, #1618): a walker on
//! Rapier's kinematic character controller, and the eye it looks through.
//!
//! It was `flint_physics::character` until #1618. A game picks its
//! controller now, so this is one package among the controllers and
//! cameras a game can choose: first person here, a vehicle's chase camera
//! in the vehicle package (#1631), an orbit camera later. Physics keeps
//! the sweep any controller uses (`PhysicsSystem::move_character_masked`,
//! the scripts' `move_character`).
//!
//! The controller plays as the first entity with a `character_controller`
//! by name (ADR 0134 decision 1). It writes the kernel's
//! [`PlayerView`]: who the player is, mouse look and the six actions the
//! controls line lists at the scene's entry, and each frame's eye.
//!
//! [`CharacterController`] works on a [`PhysicsSystem`] alone, so a test
//! or a host with no Package API drives it directly. The `player` feature
//! adds the package's part of the player ([`player::PACKAGE`]).

use flint_core::components as comp;
use flint_core::{EntityId, Vec3};

/// The name of the package's component (#1688): the kernel names it
/// nowhere since the scene pass's `second-player` became
/// `character_controller.toml`'s own rule.
pub mod components {
    /// `schemas/components/character_controller.toml`.
    pub const CHARACTER_CONTROLLER: &str = "character_controller";
}
use flint_ecs::FlintWorld;
use flint_physics::rapier::control::{
    CharacterAutostep, CharacterCollision, CharacterLength, KinematicCharacterController,
};
use flint_physics::rapier::prelude::*;
use flint_physics::PhysicsSystem;
use flint_runtime::{Eye, InputState, PlayerView};

#[cfg(feature = "player")]
pub mod player;
mod push;

/// The package's name, as its manifest says it.
pub const PACKAGE_NAME: &str = "first-person";

/// How long a jump press is remembered, in seconds
const JUMP_BUFFER_WINDOW: f32 = 0.15;

/// The input actions the controller reads. Fixed names, the controller's
/// interface (ADR 0134 decision 3): a game binds its own keys, pads and
/// touch controls to them in its input config. The player's controls line
/// lists these, from the view the package writes.
pub const MOVE_FORWARD: &str = "move_forward";
pub const MOVE_BACKWARD: &str = "move_backward";
pub const MOVE_LEFT: &str = "move_left";
pub const MOVE_RIGHT: &str = "move_right";
pub const JUMP: &str = "jump";
pub const SPRINT: &str = "sprint";
/// All six, in the controls line's order.
pub const ACTIONS: [&str; 6] = [
    MOVE_FORWARD,
    MOVE_BACKWARD,
    MOVE_LEFT,
    MOVE_RIGHT,
    JUMP,
    SPRINT,
];

/// The entity the controller plays as: the first with a
/// `character_controller`, in the world's order (ADR 0134 decision 1).
/// `None` when the scene has none.
pub fn find_player(world: &FlintWorld) -> Option<EntityId> {
    world
        .all_entities()
        .iter()
        .find(|e| {
            world
                .get_components(e.id)
                .is_some_and(|c| c.has(components::CHARACTER_CONTROLLER))
        })
        .map(|e| e.id)
}

/// The `character_controller` fields the controller reads, with the
/// fallbacks the schema's defaults repeat
/// (`packages/first-person/schemas/components/character_controller.toml`).
/// Read again every step, so a script can change them.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(crate) struct Settings {
    /// Walk speed, units a second
    pub move_speed: f32,
    /// Upward speed a jump starts with
    pub jump_force: f32,
    /// Speed times this while `sprint` is held
    pub sprint_multiplier: f32,
    /// Radians turned per unit of raw mouse motion (the field is degrees)
    pub look_sensitivity: f32,
    /// Pitch is held within +/- this, radians (the field is degrees)
    pub pitch_limit: f32,
    /// The physics world's gravity times this pulls the character down
    pub gravity_scale: f32,
    /// Tallest ledge walked up without a jump; 0 turns stepping off
    pub step_height: f32,
    /// Furthest the character is pulled down onto the ground; 0 turns it off
    pub snap_to_ground: f32,
    /// Most force a push puts on a dynamic body, newtons; 0 pushes nothing (#1766)
    pub push_force: f32,
}

impl Settings {
    pub(crate) fn of(world: &FlintWorld, id: EntityId) -> Self {
        let cc = world.view(id, components::CHARACTER_CONTROLLER);
        Self {
            move_speed: cc.f32("move_speed", 5.0),
            jump_force: cc.f32("jump_force", 6.0),
            sprint_multiplier: cc.f32("sprint_multiplier", 1.6),
            look_sensitivity: cc.f32("look_sensitivity", 0.172).to_radians(),
            pitch_limit: cc.f32("pitch_limit", 80.0).to_radians(),
            gravity_scale: cc.f32("gravity_scale", 1.0),
            step_height: cc.f32("step_height", 0.5),
            snap_to_ground: cc.f32("snap_to_ground", 0.2),
            push_force: cc.f32("push_force", 400.0),
        }
    }
}

/// First-person character controller wrapping Rapier's KinematicCharacterController
pub struct CharacterController {
    /// The Rapier character controller
    controller: KinematicCharacterController,
    /// Track which entity is the player character
    player_entity: Option<EntityId>,
    /// Current vertical velocity for gravity/jumping
    vertical_velocity: f32,
    /// Whether the character is on the ground
    grounded: bool,
    /// Remaining time in the jump input buffer (seconds). A press, taken
    /// once a frame by `frame_input`, sets it to `JUMP_BUFFER_WINDOW`; each
    /// physics step ticks it down. A jump executes whenever the character
    /// is grounded and this timer is still positive, so a press on a frame
    /// that ran no step waits for the next one.
    jump_buffer: f32,
    /// Camera yaw (horizontal look angle in radians)
    yaw: f32,
    /// Camera pitch (vertical look angle in radians)
    pitch: f32,
    /// What this step's sweep met, kept between steps for its capacity
    collisions: Vec<CharacterCollision>,
    /// The step's pushes, likewise
    pushes: Vec<push::Push>,
    /// The `transform.position` the last step wrote, to tell a script's
    /// write from the controller's own (#1733). `None` until a step writes.
    written: Option<Vec3>,
    /// What the step before the last wrote: the eye is drawn between it and
    /// `written` by the share of a step physics draws bodies at (#1683).
    /// After a teleport, the place it was put.
    was: Option<Vec3>,
}

impl Default for CharacterController {
    fn default() -> Self {
        Self::new()
    }
}

impl CharacterController {
    pub fn new() -> Self {
        let controller = KinematicCharacterController {
            offset: CharacterLength::Absolute(0.01),
            autostep: Some(CharacterAutostep {
                max_height: CharacterLength::Absolute(0.5),
                min_width: CharacterLength::Absolute(0.2),
                include_dynamic_bodies: false,
            }),
            snap_to_ground: Some(CharacterLength::Absolute(0.2)),
            ..KinematicCharacterController::default()
        };

        Self {
            controller,
            player_entity: None,
            vertical_velocity: 0.0,
            grounded: false,
            jump_buffer: 0.0,
            yaw: 0.0,
            pitch: 0.0,
            collisions: Vec::new(),
            pushes: Vec::new(),
            written: None,
            was: None,
        }
    }

    /// The scene's entry, after physics made its bodies: find the player
    /// ([`find_player`]), face its `start_yaw`, and tell physics the
    /// controller moves its body, so the step doesn't move it back to its
    /// transform. Returns the player.
    pub fn enter(&mut self, world: &FlintWorld, physics: &mut PhysicsSystem) -> Option<EntityId> {
        let player = find_player(world)?;
        self.set_player_entity(player);
        self.face_start(world);
        self.written = None;
        self.was = None;
        physics.drive(player);
        Some(player)
    }

    /// Set which entity is the player character
    pub fn set_player_entity(&mut self, entity_id: EntityId) {
        if self.player_entity != Some(entity_id) {
            self.written = None;
            self.was = None;
        }
        self.player_entity = Some(entity_id);
    }

    /// A script's `set_position` since the last step (#1733): the
    /// transform no longer holds what the controller wrote, so the body is
    /// put there before the step sweeps from it. Without this the step
    /// began from the body's pose and wrote it back over the script's.
    /// A teleport stops a fall (a checkpoint isn't reached at the speed
    /// the player was falling) and leaves the walk to the next sweep.
    fn follow_teleport(
        &mut self,
        world: &FlintWorld,
        physics: &mut PhysicsSystem,
        entity_id: EntityId,
        body_handle: RigidBodyHandle,
    ) {
        let Some(written) = self.written else {
            return;
        };
        let Some(at) = world.get_transform(entity_id).map(|t| t.position) else {
            return;
        };
        if at == written {
            return;
        }
        if let Some(body) = physics.bodies_mut().get_mut(body_handle) {
            let pose = Isometry::from_parts(vector![at.x, at.y, at.z].into(), *body.rotation());
            // Both the pose and the next kinematic pose, so the step
            // carries no velocity from the old place to the new one
            body.set_position(pose, true);
            body.set_next_kinematic_position(pose);
        }
        self.vertical_velocity = 0.0;
        self.grounded = false;
        self.written = Some(at);
        // Nothing to blend across a teleport: the eye is where it was put
        self.was = Some(at);
    }

    /// Get the player entity
    pub fn player_entity(&self) -> Option<EntityId> {
        self.player_entity
    }

    /// Whether the last step ended on the ground.
    pub fn grounded(&self) -> bool {
        self.grounded
    }

    /// Camera yaw angle in radians (horizontal look)
    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    /// Camera pitch angle in radians (vertical look)
    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// Face the scene's `start_yaw` (degrees about +Y; 0 faces +Z, 90 faces
    /// +X), level, when the player entity is found.
    fn face_start(&mut self, world: &FlintWorld) {
        let Some(id) = self.player_entity else {
            return;
        };
        self.yaw = world
            .view(id, components::CHARACTER_CONTROLLER)
            .f32("start_yaw", 0.0)
            .to_radians();
        self.pitch = 0.0;
    }

    /// Who the scene is played as, written into the kernel's view at the
    /// scene's entry (ADR 0138 decision 4): the player, mouse look, and the
    /// six actions for the controls line. Nothing without a player.
    pub fn enter_view(&self, view: &mut PlayerView) {
        let Some(player) = self.player_entity else {
            return;
        };
        view.player = Some(player);
        view.mouse_look = true;
        view.controls = &ACTIONS;
    }

    /// The player's eye after the frame's fixed steps: the entity's
    /// position at eye height, looking along the controller's yaw and
    /// pitch. Nothing without a player, so the camera stays where the scene
    /// and the scripts put it.
    pub fn place_eye(&self, world: &FlintWorld, view: &mut PlayerView) {
        self.place_eye_at(world, view, 1.0);
    }

    /// [`place_eye`](Self::place_eye) for a frame drawn `alpha` of a step
    /// after the last step (#1683, `PhysicsSystem::drawn_alpha`): the walk
    /// is written once a step, so the eye is drawn between the last two
    /// steps' places by that share, as physics draws the bodies around it,
    /// and moves on every frame at 144 Hz. The look is the frame's own. A
    /// script's move since the last step is drawn where it put the walker.
    pub fn place_eye_at(&self, world: &FlintWorld, view: &mut PlayerView, alpha: f32) {
        if self.player_entity.is_none() {
            return;
        }
        let mut position = self.camera_position(world);
        let at = self
            .player_entity
            .and_then(|id| world.get_transform(id))
            .map(|t| t.position);
        if let (Some(was), Some(written), Some(at)) = (self.was, self.written, at) {
            if at == written && alpha < 1.0 {
                let t = alpha.clamp(0.0, 1.0);
                position.x += (was.x - written.x) * (1.0 - t);
                position.y += (was.y - written.y) * (1.0 - t);
                position.z += (was.z - written.z) * (1.0 - t);
            }
        }
        view.eye = Some(Eye {
            position,
            target: self.camera_target(position),
            yaw: self.yaw,
            pitch: self.pitch,
            // The camera's own field of view, and no roll: a walker's
            // eye stays level (#1631 added both for the chase camera)
            fov: None,
            roll: 0.0,
        });
    }

    /// The frame's share of input, taken once a frame before the fixed
    /// steps (#728): mouse look turns the view, and a jump press is
    /// buffered for the steps to come. Read inside each step, a frame of
    /// two steps turned twice as far, and a frame of none (most frames
    /// above 60 Hz) lost its motion and its press.
    pub fn frame_input(&mut self, input: &InputState, world: &FlintWorld) {
        let Some(id) = self.player_entity else {
            return;
        };
        if world.get_components(id).is_none() {
            return;
        }
        let settings = Settings::of(world, id);
        let (raw_dx, raw_dy) = input.raw_mouse_delta();
        self.yaw -= raw_dx as f32 * settings.look_sensitivity;
        self.pitch -= raw_dy as f32 * settings.look_sensitivity;
        let limit = settings.pitch_limit.abs();
        self.pitch = self.pitch.clamp(-limit, limit);

        if input.is_action_just_pressed(JUMP) {
            self.jump_buffer = JUMP_BUFFER_WINDOW;
        }
    }

    /// One fixed step of walking, falling and jumping, before physics'
    /// sync-in (the step's `Control` stage). Look and the jump press come
    /// from `frame_input`; a step reads only what is held. Nothing, and no
    /// scope, without a player.
    pub fn update(
        &mut self,
        input: &InputState,
        world: &mut FlintWorld,
        physics: &mut PhysicsSystem,
        dt: f64,
    ) {
        let Some(entity_id) = self.player_entity else {
            return;
        };
        flint_core::scope!("first_person::walk");

        let Some(body_handle) = physics.body_of(entity_id) else {
            return;
        };
        let Some(collider_handle) = physics.collider_of(entity_id) else {
            return;
        };

        // Read every step, so a script can change them; the view takes an
        // integer (`move_speed = 8` was 5.0, the default, before #685).
        if world.get_components(entity_id).is_none() {
            return;
        }
        self.follow_teleport(world, physics, entity_id, body_handle);
        let settings = Settings::of(world, entity_id);
        let (move_speed, jump_force) = (settings.move_speed, settings.jump_force);
        self.controller.autostep = (settings.step_height > 0.0).then_some(CharacterAutostep {
            max_height: CharacterLength::Absolute(settings.step_height),
            min_width: CharacterLength::Absolute(0.2),
            include_dynamic_bodies: false,
        });
        self.controller.snap_to_ground = (settings.snap_to_ground > 0.0)
            .then_some(CharacterLength::Absolute(settings.snap_to_ground));

        // Compute movement direction from input (relative to yaw)
        let mut move_dir = Vec3::ZERO;
        if input.is_action_pressed(MOVE_FORWARD) {
            move_dir.z -= 1.0;
        }
        if input.is_action_pressed(MOVE_BACKWARD) {
            move_dir.z += 1.0;
        }
        if input.is_action_pressed(MOVE_LEFT) {
            move_dir.x -= 1.0;
        }
        if input.is_action_pressed(MOVE_RIGHT) {
            move_dir.x += 1.0;
        }

        // Rotate movement by yaw to align with camera direction.
        // Camera forward is (sin(yaw), 0, cos(yaw)) and screen-right is
        // forward×up = (-cos(yaw), 0, sin(yaw)), so local -Z maps to
        // forward and local +X maps to screen-right.
        let cos_yaw = self.yaw.cos();
        let sin_yaw = self.yaw.sin();
        let world_move = Vec3::new(
            -move_dir.x * cos_yaw - move_dir.z * sin_yaw,
            0.0,
            move_dir.x * sin_yaw - move_dir.z * cos_yaw,
        );

        // Normalize horizontal movement
        let horizontal_len = (world_move.x * world_move.x + world_move.z * world_move.z).sqrt();
        let horizontal = if horizontal_len > 0.001 {
            let speed_mult = if input.is_action_pressed(SPRINT) {
                settings.sprint_multiplier
            } else {
                1.0
            };
            Vec3::new(
                world_move.x / horizontal_len * move_speed * speed_mult,
                0.0,
                world_move.z / horizontal_len * move_speed * speed_mult,
            )
        } else {
            Vec3::ZERO
        };

        // A press `frame_input` buffered is remembered for JUMP_BUFFER_WINDOW seconds
        self.jump_buffer = (self.jump_buffer - dt as f32).max(0.0);

        // Gravity and jumping
        if self.grounded {
            self.vertical_velocity = -0.1; // Small downward force to stay grounded
            if self.jump_buffer > 0.0 {
                self.vertical_velocity = jump_force;
                self.jump_buffer = 0.0;
            }
        } else {
            self.vertical_velocity += physics.gravity().y * settings.gravity_scale * dt as f32;
        }

        // Build desired translation
        let desired = vector![
            horizontal.x * dt as f32,
            self.vertical_velocity * dt as f32,
            horizontal.z * dt as f32
        ];

        // Use Rapier's character controller to compute corrected movement.
        // It meets what its collider meets: `collider.layer` and `mask`
        // (#729), so a player whose mask leaves out `pickup` walks through
        // pickups.
        let collider = physics.colliders().get(collider_handle).unwrap();
        let shape = collider.shared_shape().clone();
        let start = *physics.bodies().get(body_handle).unwrap().position();
        self.collisions.clear();
        let collisions = &mut self.collisions;
        let corrected = self.controller.move_shape(
            dt as f32,
            physics.bodies(),
            physics.colliders(),
            physics.queries(),
            collider.shape(),
            physics.bodies().get(body_handle).unwrap().position(),
            desired,
            QueryFilter::default()
                .exclude_rigid_body(body_handle)
                .exclude_sensors()
                .groups(collider.collision_groups()),
            |hit| collisions.push(hit),
        );

        // What it walked into gives way, if it can (#1766): a dynamic body
        // takes the walker's speed along the contact, at `push_force` at
        // most, so a crate slides ahead and a boulder barely creeps.
        let after = Isometry::from_parts(
            (start.translation.vector + corrected.translation).into(),
            start.rotation,
        );
        push::push_bodies(
            physics,
            &self.collisions,
            shape.as_ref(),
            &after,
            desired / dt as f32,
            settings.push_force,
            dt as f32,
            &mut self.pushes,
        );

        // If we just landed and have a buffered jump, apply it immediately
        if corrected.grounded && !self.grounded && self.jump_buffer > 0.0 {
            self.vertical_velocity = jump_force;
            self.jump_buffer = 0.0;
        }
        self.grounded = corrected.grounded;

        // Apply the corrected movement to the kinematic body
        if let Some(body) = physics.bodies_mut().get_mut(body_handle) {
            let current = *body.position();
            let new_pos = Isometry::new(
                current.translation.vector + corrected.translation,
                current.rotation.scaled_axis(),
            );
            body.set_next_kinematic_position(new_pos);
        }

        // Write back to Flint transform, remembering what was written so
        // the next step can tell a script's write from this one
        if let Some(body) = physics.bodies().get(body_handle) {
            let pos = body.translation();
            self.was = self.written;
            self.written = Some(Vec3::new(pos.x, pos.y, pos.z));
            if let Some(mut components) = world.get_components_mut(entity_id) {
                let position_value = toml::Value::Array(vec![
                    toml::Value::Float(pos.x as f64),
                    toml::Value::Float(pos.y as f64),
                    toml::Value::Float(pos.z as f64),
                ]);
                components.set_field(comp::TRANSFORM, "position", position_value);
            }
        }
    }

    /// Get the camera position (player position + eye height)
    pub fn camera_position(&self, world: &FlintWorld) -> Vec3 {
        let entity_id = match self.player_entity {
            Some(id) => id,
            None => return Vec3::new(0.0, 2.0, 0.0),
        };

        let transform = world.get_transform(entity_id).unwrap_or_default();

        // Eye height: 85% of character_controller.height, 1.5 when unset
        let eye_offset = world
            .view(entity_id, components::CHARACTER_CONTROLLER)
            .opt_f32("height")
            .map(|h| h * 0.85)
            .unwrap_or(1.5);

        Vec3::new(
            transform.position.x,
            transform.position.y + eye_offset,
            transform.position.z,
        )
    }

    /// Get the camera target point (position + forward direction from yaw/pitch)
    pub fn camera_target(&self, camera_pos: Vec3) -> Vec3 {
        let forward_x = self.pitch.cos() * self.yaw.sin();
        let forward_y = self.pitch.sin();
        let forward_z = self.pitch.cos() * self.yaw.cos();

        Vec3::new(
            camera_pos.x + forward_x,
            camera_pos.y + forward_y,
            camera_pos.z + forward_z,
        )
    }
}

#[cfg(test)]
mod heightfield_tests;
#[cfg(test)]
mod push_tests;
#[cfg(test)]
mod tests;
