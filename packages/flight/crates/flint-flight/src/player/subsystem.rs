//! The craft's subsystem: a scene's craft, flown each fixed step and handed
//! to scripts and the screen at the frame's stages.

use super::camera::{self, CameraModifiers, CameraTuning, FlightCamera, Followed};
use super::model::{mouse_stick, vec3_value, Craft, Input, MouseX, Pilot, Tuning};
use crate::{FLIGHT_CAMERA, FLIGHT_CONTROLLER, FLIGHT_INPUT, FLIGHT_STATE};
use flint_core::components::TRANSFORM;
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::{FixedCtx, Resources, SceneCtx, Stage, StageCtx, Subsystem};
use flint_runtime::{InputState, PlayerView};
use toml::Value;

/// The subsystem's name: the game-state policy name it would pause by, and
/// what logs call it.
pub const NAME: &str = "flight";

/// The actions a player's craft reads unless its `flight_controller.actions`
/// says others: what the controls line lists for the player it follows.
pub const ACTIONS: [&str; 6] = ["pitch", "yaw", "roll", "thrust", "strafe", "boost"];

/// A scene's craft.
pub struct Flight {
    crafts: Vec<Craft>,
    /// The world's next id when the craft were last looked for: one spawned
    /// since is picked up at the next step.
    looked_at: EntityId,
    steps: u64,
    camera: Option<FlightCamera>,
    /// The followed craft the view was last told is the player: told once,
    /// so a script's `set_player` after it stands (#1667)
    said: Option<EntityId>,
    /// The fixed steps since the last `Stage::View`
    frame_steps: u32,
    /// Where the pointer was when the scene began: the mouse stick waits
    /// for it to move, so a pointer that never came over the window (a
    /// playtest, a pad player) steers nothing
    pointer_at_start: Option<(f64, f64)>,
    mouse_live: bool,
}

/// The subsystem for a scene with any `flight_controller`.
pub fn for_scene(ctx: &mut SceneCtx) -> Option<Box<dyn Subsystem>> {
    if ctx
        .world
        .entities_with_component(FLIGHT_CONTROLLER)
        .is_empty()
    {
        return None;
    }
    let mut flight = Flight::new(ctx.world);
    // The followed craft is who the game is played as, before the scripts'
    // `on_init` and the first frame, as the vehicle's builder says its own
    flight.enter_view(ctx.resources);
    Some(Box::new(flight))
}

fn float(v: f32) -> Value {
    Value::Float(v as f64)
}

fn id_value(id: Option<EntityId>) -> Value {
    Value::Integer(id.map_or(-1, |e| e.raw() as i64))
}

impl Flight {
    /// The world's craft.
    pub fn new(world: &FlintWorld) -> Self {
        let mut flight = Self {
            crafts: Vec::new(),
            looked_at: EntityId::from_raw(0),
            steps: 0,
            camera: None,
            said: None,
            frame_steps: 0,
            pointer_at_start: None,
            mouse_live: false,
        };
        flight.find(world);
        flight
    }

    /// Picks up the craft the world has that it doesn't, and drops the ones
    /// it no longer has.
    fn find(&mut self, world: &FlintWorld) {
        let ids = world.entities_with_component(FLIGHT_CONTROLLER);
        self.crafts.retain(|c| ids.contains(&c.entity));
        for &entity in ids {
            if !self.crafts.iter().any(|c| c.entity == entity) {
                self.crafts.push(Craft::new(world, entity));
            }
        }
        self.looked_at = world.next_id();
        let ids: Vec<EntityId> = self.crafts.iter().map(|c| c.entity).collect();
        let followed = camera::followed(world, &ids);
        if self.camera.as_ref().map(|c| c.entity) != followed {
            self.camera = followed.map(FlightCamera::new);
        }
    }

    /// The camera, for a test.
    pub fn camera(&self) -> Option<&FlightCamera> {
        self.camera.as_ref()
    }

    /// The craft, for a test.
    pub fn crafts(&self) -> &[Craft] {
        &self.crafts
    }

    /// The fixed steps it has heard.
    pub fn steps(&self) -> u64 {
        self.steps
    }

    /// Who the game is played as, into the kernel's view: the followed
    /// craft, which doesn't look with the mouse (the mouse is its stick)
    /// and reads the flight actions.
    fn enter_view(&mut self, resources: &mut Resources) {
        let Some(camera) = &self.camera else {
            return;
        };
        if let Some(view) = resources.get_mut::<PlayerView>() {
            view.player = Some(camera.entity);
            view.mouse_look = false;
            view.controls = &ACTIONS;
            self.said = Some(camera.entity);
        }
    }

    /// One step of the camera from where the craft is now.
    fn step_camera(&mut self, world: &FlintWorld, dt: f32) {
        let Some(camera) = &mut self.camera else {
            return;
        };
        let Some(at) = Followed::read(world, camera.entity) else {
            return;
        };
        let tuning = CameraTuning::read(world, camera.entity);
        let mods = CameraModifiers::read(world, camera.entity);
        camera.step(&at, &tuning, &mods, dt);
    }

    /// The frame's eye (`Stage::View`): the camera's last step for the
    /// frame's steps, or its first placement, then the eye drawn between
    /// steps as physics drew the craft, and the modifiers back to neutral.
    pub fn place_eye(&mut self, world: &mut FlintWorld, fixed_dt: f32, resources: &mut Resources) {
        let steps = std::mem::take(&mut self.frame_steps);
        let Some(entity) = self.camera.as_ref().map(|c| c.entity) else {
            self.said = None;
            return;
        };
        if !world.contains(entity) {
            return;
        }
        if steps > 0 {
            self.step_camera(world, fixed_dt);
        }
        let mods = CameraModifiers::read(world, entity);
        let alpha = flint_physics::of(resources).map_or(1.0, |p| p.drawn_alpha()) as f32;
        if let (Some(view), false) = (resources.get_mut::<PlayerView>(), mods.release) {
            if self.said != Some(entity) {
                view.player = Some(entity);
                self.said = Some(entity);
            }
            view.eye = match self.camera.as_ref() {
                // Before its first step (a capture steps nothing): where it
                // would be placed, kept for nothing
                Some(c) if c.shot.is_none() => {
                    let mut first = c.clone();
                    let tuning = CameraTuning::read(world, entity);
                    Followed::read(world, entity).and_then(|at| {
                        first.step(&at, &tuning, &mods, fixed_dt);
                        first.eye(&mods)
                    })
                }
                Some(c) => c.eye_at(&mods, alpha),
                None => None,
            };
        }
        if mods != CameraModifiers::default() {
            if let Some(mut c) = world.get_components_mut(entity) {
                for (field, neutral) in camera::neutral() {
                    c.set_field(FLIGHT_CAMERA, field, neutral);
                }
            }
        }
    }

    /// `flight_state`, from the last step.
    pub fn write_state(&self, world: &mut FlintWorld) {
        for craft in &self.crafts {
            let s = &craft.snapshot;
            if let Some(mut c) = world.get_components_mut(craft.entity) {
                let fields = [
                    ("speed", float(s.speed)),
                    ("velocity", vec3_value(s.velocity)),
                    ("forward", vec3_value(s.forward)),
                    ("up", vec3_value(s.up)),
                    ("rates", vec3_value(s.rates)),
                    ("target_speed", float(s.target_speed)),
                    ("boosting", Value::Boolean(s.boosting)),
                    ("contact", Value::Boolean(s.contact)),
                    ("contact_normal", vec3_value(s.contact_normal)),
                    ("contact_entity", id_value(s.contact_entity)),
                    ("impact", float(s.impact)),
                ];
                for (field, value) in fields {
                    c.set_field(FLIGHT_STATE, field, value);
                }
            }
        }
    }

    /// A player-flown craft's input, from the frame's actions and the
    /// mouse's virtual stick.
    pub fn write_player_input(&mut self, world: &mut FlintWorld, input: &InputState) {
        // The pointer counts once it has moved since the scene began
        let pointer = input.mouse_position;
        let start = *self.pointer_at_start.get_or_insert(pointer);
        self.mouse_live |= pointer != start;
        for craft in &self.crafts {
            let tuning = Tuning::read(world, craft.entity);
            if tuning.pilot != Pilot::Player {
                continue;
            }
            let control = world.view(craft.entity, FLIGHT_CONTROLLER);
            let actions = control.raw("actions").and_then(Value::as_table);
            let action = |role: &str| -> String {
                actions
                    .and_then(|t| t.get(role))
                    .and_then(Value::as_str)
                    .unwrap_or(role)
                    .to_string()
            };
            let mut pitch = input.action_value(&action("pitch"));
            let mut yaw = input.action_value(&action("yaw"));
            let mut roll = input.action_value(&action("roll"));
            if tuning.mouse && self.mouse_live {
                let [up, side] = mouse_stick(&tuning, pointer, input.screen_size());
                pitch += up;
                match tuning.mouse_x {
                    MouseX::Yaw => yaw += side,
                    MouseX::Roll => roll += side,
                }
            }
            if tuning.invert_pitch {
                pitch = -pitch;
            }
            let stick = [pitch, yaw, roll].map(|x| x.clamp(-1.0, 1.0));
            let throttle = input.action_value(&action("thrust")).clamp(-1.0, 1.0);
            let strafe = input.action_value(&action("strafe")).clamp(-1.0, 1.0);
            let boost = input.is_action_pressed(&action("boost"));
            if let Some(mut c) = world.get_components_mut(craft.entity) {
                c.set_field(FLIGHT_INPUT, "stick", vec3_value(stick));
                c.set_field(FLIGHT_INPUT, "throttle", float(throttle));
                c.set_field(FLIGHT_INPUT, "strafe", float(strafe));
                c.set_field(FLIGHT_INPUT, "boost", Value::Boolean(boost));
            }
        }
    }

    /// The bank children's poses between the last two steps, and each
    /// frame's steer let go (`flight_steer_toward` is a frame's).
    pub fn after_steps(&self, world: &mut FlintWorld, alpha: f32) {
        for craft in &self.crafts {
            if craft.steps > 0 {
                if let Some((child, q)) = craft.bank_pose(alpha) {
                    if let Some(mut c) = world.get_components_mut(child) {
                        c.set_field(
                            TRANSFORM,
                            "rotation_quat",
                            Value::Array(q.iter().map(|x| float(*x)).collect()),
                        );
                    }
                }
            }
            let steering = world
                .view(craft.entity, FLIGHT_INPUT)
                .bool("steering", false);
            if !steering {
                continue;
            }
            let roll = world
                .view(craft.entity, FLIGHT_INPUT)
                .vec3("stick", [0.0; 3])[2];
            if let Some(mut c) = world.get_components_mut(craft.entity) {
                c.set_field(FLIGHT_INPUT, "steering", Value::Boolean(false));
                c.set_field(FLIGHT_INPUT, "stick", vec3_value([0.0, 0.0, roll]));
            }
        }
    }
}

impl Subsystem for Flight {
    fn name(&self) -> &'static str {
        NAME
    }

    fn script_modules(&self) -> &[&'static str] {
        &[super::module::MODULE]
    }

    fn update(&mut self, stage: Stage, ctx: &mut StageCtx) {
        match stage {
            Stage::PreScripts => {
                self.write_state(ctx.world);
                self.write_player_input(ctx.world, ctx.input);
            }
            Stage::View => {
                self.place_eye(ctx.world, ctx.clock.fixed_timestep as f32, ctx.resources)
            }
            Stage::Physics => {
                let alpha = flint_physics::of(ctx.resources).map_or(1.0, |p| p.drawn_alpha());
                self.after_steps(ctx.world, alpha as f32)
            }
            _ => {}
        }
    }

    /// One fixed step: each craft's tuning and input read, its rates and
    /// velocity set for Rapier's step to integrate (ADR 0137 section 3a).
    fn fixed_update(&mut self, ctx: &mut FixedCtx) {
        self.steps += 1;
        let dt = ctx.dt as f32;
        // The camera's step for the step before this one in the frame, from
        // the pose it left (the frame's last is at `View`)
        if ctx.step.0 > 0 {
            self.step_camera(ctx.world, dt);
        }
        self.frame_steps += 1;
        if ctx.world.next_id() != self.looked_at {
            self.find(ctx.world);
        }
        for craft in &mut self.crafts {
            if !ctx.world.contains(craft.entity) {
                continue;
            }
            let tuning = Tuning::read(ctx.world, craft.entity);
            let input = Input::read(ctx.world, craft.entity);
            let Some(physics) = flint_physics::of_mut(ctx.resources) else {
                return;
            };
            let Some(stick) = craft.step(physics, &tuning, &input, dt) else {
                continue;
            };
            if input.steer_toward.is_some() {
                if let Some(mut c) = ctx.world.get_components_mut(craft.entity) {
                    c.set_field(FLIGHT_INPUT, "stick", vec3_value(stick));
                }
            }
        }
    }
}
