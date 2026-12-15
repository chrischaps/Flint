//! Craft in an empty sky, stepped as the player steps them: physics'
//! `fixed_update_in` over the run's resources, the subsystem's
//! `fixed_update` inside it, and the frame's stages around the steps (the
//! vehicle package's harness, for this body).

use super::camera::{roll_for_up, CameraModifiers};
use super::model::{
    follow, mouse_stick, rates_after, steer_stick, velocity_after, Input, Quat, Tuning, V3,
};
use super::Flight;
use crate::{FLIGHT_CAMERA, FLIGHT_CONTROLLER, FLIGHT_INPUT, FLIGHT_STATE};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_package::{FixedCtx, Resources, Subsystem};
use flint_physics::PhysicsSystem;
use flint_runtime::{EventBus, Eye, InputState, PlayerView, StateConfig};

const STEP: f64 = 1.0 / 60.0;

fn table(text: &str) -> toml::Value {
    toml::Value::Table(text.parse::<toml::Table>().expect("test TOML"))
}

fn put(world: &mut FlintWorld, id: EntityId, component: &str, text: &str) {
    world
        .set_component(id, component, table(text))
        .expect("component set");
}

fn f(v: f64) -> toml::Value {
    toml::Value::Float(v)
}

fn vec3(v: [f64; 3]) -> toml::Value {
    toml::Value::Array(v.iter().map(|c| f(*c)).collect())
}

/// A 2 x 0.6 x 3 m craft at `at`, facing -Z, flown by its script input
/// (`extra` adds controller fields), with no gravity.
fn craft(world: &mut FlintWorld, name: &str, at: [f32; 3], extra: &str) -> EntityId {
    let c = world.spawn(name).unwrap();
    put(
        world,
        c,
        "transform",
        &format!("position = [{}, {}, {}]", at[0], at[1], at[2]),
    );
    put(
        world,
        c,
        "rigidbody",
        "body_type = \"dynamic\"\ngravity_scale = 0.0\nmass = 800.0",
    );
    put(
        world,
        c,
        "collider",
        "shape = \"box\"\nsize = [2.0, 0.6, 3.0]\nfriction = 0.2",
    );
    put(
        world,
        c,
        FLIGHT_CONTROLLER,
        &format!("pilot = \"script\"\n{extra}"),
    );
    put(world, c, FLIGHT_INPUT, "");
    c
}

struct Run {
    world: FlintWorld,
    events: EventBus,
    input: InputState,
    policy: StateConfig,
    resources: Resources,
    flight: Flight,
}

impl Run {
    fn new(world: FlintWorld) -> Self {
        let flight = Flight::new(&world);
        Self {
            world,
            events: EventBus::new(),
            input: InputState::new(),
            policy: StateConfig::playing(),
            resources: {
                let mut resources = Resources::new();
                resources.insert(PhysicsSystem::new());
                resources
            },
            flight,
        }
    }

    fn frame(&mut self, steps: u32) {
        self.frame_drawn(steps, None);
    }

    /// One frame of `steps` fixed steps, its bodies drawn `alpha` of a step
    /// after the last when given, as physics' subsystem draws them at
    /// `Stage::View` (#1683), before the camera's eye.
    fn frame_drawn(&mut self, steps: u32, alpha: Option<f64>) {
        self.flight.write_state(&mut self.world);
        self.flight.write_player_input(&mut self.world, &self.input);
        flint_physics::of_mut(&mut self.resources)
            .expect("physics")
            .begin_frame_steps(steps as usize);
        for i in 0..steps {
            let Self {
                world,
                events,
                input,
                policy,
                resources,
                flight,
            } = self;
            PhysicsSystem::fixed_update_in(
                resources,
                world,
                STEP,
                events,
                |resources, world, events| {
                    flight.fixed_update(&mut FixedCtx {
                        world,
                        dt: STEP,
                        step: (i, steps),
                        input,
                        events,
                        policy,
                        resources,
                    });
                },
            )
            .unwrap();
        }
        if let Some(alpha) = alpha {
            flint_physics::of_mut(&mut self.resources)
                .expect("physics")
                .draw_between_steps(&mut self.world, alpha);
        }
        self.resources
            .get_or_insert_with(PlayerView::default)
            .new_frame();
        self.flight
            .place_eye(&mut self.world, STEP as f32, &mut self.resources);
        self.flight
            .after_steps(&mut self.world, alpha.unwrap_or(1.0) as f32);
    }

    fn eye(&self) -> Option<Eye> {
        self.resources.get::<PlayerView>().and_then(|v| v.eye)
    }

    fn seconds(&mut self, seconds: f64) {
        for _ in 0..(seconds / STEP).round() as u32 {
            self.frame(1);
        }
    }

    fn set_input(&mut self, id: EntityId, field: &str, value: toml::Value) {
        self.world
            .set_field(id, FLIGHT_INPUT, field, value)
            .unwrap();
    }

    fn stick(&mut self, id: EntityId, s: [f64; 3]) {
        self.set_input(id, "stick", vec3(s));
    }

    fn body(&self, id: EntityId) -> (V3, Quat, V3) {
        let p = flint_physics::of(&self.resources).unwrap();
        let b = &p.bodies()[p.body_of(id).unwrap()];
        (*b.translation(), *b.rotation(), *b.linvel())
    }
}

fn degrees_between(a: V3, b: V3) -> f32 {
    // atan2, not acos: an f32 acos reads two equal vectors up to 0.02
    // degrees apart
    let (a, b) = (a.normalize(), b.normalize());
    a.cross(&b).norm().atan2(a.dot(&b)).to_degrees()
}

/// The model's own sum, with no Rapier: each step the rates and velocity
/// the controller sets, then the position and rotation they integrate to
/// (Rapier's `integrate`: `x + v dt`, `exp(w dt) q`).
fn reference(tuning: &Tuning, start: (V3, Quat, V3, V3), steps: &[[f32; 3]]) -> (V3, Quat, V3) {
    let (mut p, mut q, mut v, mut rates) = start;
    let dt = STEP as f32;
    for stick in steps {
        let input = Input {
            stick: *stick,
            ..Input::default()
        };
        rates = rates_after(tuning, rates, &q, *stick, dt);
        v = velocity_after(tuning, &q, v, &input, dt);
        let spin = q * rates;
        p += v * dt;
        q = Quat::new(spin * dt) * q;
    }
    (p, q, v)
}

/// Flies `id` straight for a second and a half (to its cruise speed), then
/// `held` for `seconds`, then lets go for `after` seconds: the body before
/// the move, and at its end.
fn fly(
    run: &mut Run,
    id: EntityId,
    held: [f64; 3],
    seconds: f64,
    after: f64,
) -> ((V3, Quat, V3), (V3, Quat, V3)) {
    run.seconds(1.5);
    let before = run.body(id);
    run.stick(id, held);
    run.seconds(seconds);
    run.stick(id, [0.0; 3]);
    run.seconds(after);
    (before, run.body(id))
}

#[test]
fn a_loop_held_for_its_time_comes_back_level_where_the_maths_says() {
    let mut world = FlintWorld::new();
    let c = craft(&mut world, "craft", [0.0, 100.0, 0.0], "");
    let mut run = Run::new(world);
    let tuning = Tuning::read(&run.world, c);
    // 360 degrees at 90 a second: four seconds held, then a second let go
    let held = 360.0 / tuning.pitch_rate.to_degrees() as f64;
    let (before, after) = fly(&mut run, c, [1.0, 0.0, 0.0], held, 1.0);
    let nose = after.1 * -V3::z();
    let up = after.1 * V3::y();
    let turned = degrees_between(nose, V3::new(0.0, 0.0, -1.0));
    eprintln!(
        "loop: from {:?} to {:?}, nose {turned:.4} degrees off, up {:?}, speed {:.3}",
        before.0,
        after.0,
        up,
        after.2.norm()
    );
    assert!(
        turned < 0.2,
        "the nose comes back where it was: {turned} degrees"
    );
    assert!(degrees_between(up, V3::y()) < 0.2, "upright again: {up:?}");
    // Where the model's own sum says, to the centimetre
    let steps = (held / STEP).round() as usize;
    let mut sticks = vec![[1.0, 0.0, 0.0]; steps];
    sticks.extend(vec![[0.0; 3]; (1.0 / STEP).round() as usize]);
    let (p, q, v) = reference(
        &tuning,
        (before.0, before.1, before.2, V3::zeros()),
        &sticks,
    );
    let off = (p - after.0).norm();
    eprintln!(
        "the model's sum: {p:?}, Rapier {:?}: {off:.4} m apart",
        after.0
    );
    assert!(off < 0.05, "Rapier flies the model's sum: {off} m off");
    assert!(q.angle_to(&after.1).to_degrees() < 0.05);
    assert!((v - after.2).norm() < 0.01);
    // And it is a loop: back to its start height and line, gone round once
    assert!(
        (after.0.y - before.0.y).abs() < 1.0,
        "the height it started at: {after:?}"
    );
    assert!(after.0.x.abs() < 1e-3, "on its line: {}", after.0.x);
}

#[test]
fn a_roll_turns_the_craft_about_its_nose_and_leaves_its_path_straight() {
    let mut world = FlintWorld::new();
    // No auto level: the roll's own sum, which comes back to 360 degrees
    let c = craft(&mut world, "craft", [0.0, 100.0, 0.0], "auto_level = 0.0");
    let mut run = Run::new(world);
    let tuning = Tuning::read(&run.world, c);
    let held = 360.0 / tuning.roll_rate.to_degrees() as f64;
    // Half way round it is upside down
    run.seconds(1.5);
    run.stick(c, [0.0, 0.0, 1.0]);
    // (whole steps either side: 66 and 54 of the 120)
    run.seconds(held / 2.0 + 0.1);
    let (_, q, _) = run.body(c);
    assert!(
        (q * V3::y()).y < -0.95,
        "inverted half way: {:?}",
        q * V3::y()
    );
    run.seconds(held / 2.0 - 0.1);
    run.stick(c, [0.0; 3]);
    run.seconds(1.0);
    let (p, q, v) = run.body(c);
    let up = q * V3::y();
    eprintln!("roll: up {up:?} at {p:?}");
    assert!(
        degrees_between(up, V3::y()) < 0.1,
        "round once and upright: {up:?}"
    );
    assert!(
        degrees_between(q * -V3::z(), -V3::z()) < 1e-3,
        "the nose never moved"
    );
    assert!(
        p.x.abs() < 1e-3 && (p.y - 100.0).abs() < 1e-3,
        "a straight line: {p:?}"
    );
    assert!(
        (v.norm() - tuning.cruise_speed).abs() < 0.01,
        "at cruise: {v:?}"
    );
}

#[test]
fn with_assist_off_the_craft_keeps_its_velocity_while_its_nose_turns() {
    let mut world = FlintWorld::new();
    let c = craft(&mut world, "craft", [0.0, 100.0, 0.0], "assist = false");
    let g = craft(&mut world, "gripped", [50.0, 100.0, 0.0], "");
    let mut run = Run::new(world);
    // Thrust for a second, then coast
    run.set_input(c, "throttle", f(1.0));
    run.seconds(1.0);
    run.set_input(c, "throttle", f(0.0));
    run.seconds(0.5);
    let (_, _, v0) = run.body(c);
    let (_, _, g0) = run.body(g);
    // A quarter turn of yaw
    run.stick(c, [0.0, 1.0, 0.0]);
    run.stick(g, [0.0, 1.0, 0.0]);
    run.seconds(1.5);
    run.stick(c, [0.0; 3]);
    run.stick(g, [0.0; 3]);
    run.seconds(1.0);
    let (_, q, v1) = run.body(c);
    let nose = q * -V3::z();
    eprintln!("assist off: velocity {v0:?} -> {v1:?}, nose {nose:?}");
    assert!(v0.norm() > 15.0, "it had speed: {v0:?}");
    assert!(
        degrees_between(nose, -V3::z()) > 80.0,
        "its nose turned: {nose:?}"
    );
    assert!(
        (v1 - v0).norm() < 1e-3,
        "and its velocity didn't: {v0:?} -> {v1:?}"
    );
    // With the assist its travel followed the nose
    let (_, gq, g1) = run.body(g);
    let slip = degrees_between(g1, gq * -V3::z());
    assert!(
        slip < 0.5,
        "gripped, it flies where it points: {slip} degrees off"
    );
    assert!(degrees_between(g1, g0) > 80.0);
    assert!(
        (g1.norm() - g0.norm()).abs() < 0.5,
        "and the turn cost no speed"
    );
}

#[test]
fn grip_zero_drifts_with_its_speed_held_along_the_nose() {
    let tuning = Tuning {
        grip: 0.0,
        ..Tuning::default()
    };
    let q = Quat::from_axis_angle(&V3::y_axis(), std::f32::consts::FRAC_PI_2);
    // Moving -Z at cruise, nose turned to -X
    let v = V3::new(0.0, 0.0, -25.0);
    let next = velocity_after(&tuning, &q, v, &Input::default(), 0.1);
    assert!((next.z + 25.0).abs() < 1e-4, "the drift is kept: {next:?}");
    assert!(
        (next.x + 2.0).abs() < 1e-4,
        "and the nose's speed grows at its acceleration: {next:?}"
    );
    // Grip turns it by its share of the angle, keeping its speed
    let coasting = Tuning {
        acceleration: 0.0,
        ..Tuning::default()
    };
    let gripped = velocity_after(&coasting, &q, v, &Input::default(), 0.1);
    assert!((gripped.norm() - 25.0).abs() < 1e-3, "{gripped:?}");
    let share = follow(6.0, 0.1);
    let turned = degrees_between(gripped, v);
    assert!(
        (turned - 90.0 * share).abs() < 0.01,
        "{turned} degrees of {}",
        90.0 * share
    );
}

#[test]
fn at_boost_speed_it_does_not_tunnel_through_a_thin_wall() {
    let mut world = FlintWorld::new();
    let c = craft(
        &mut world,
        "craft",
        [0.0, 100.0, 0.0],
        "boost_speed = 150.0\nacceleration = 400.0",
    );
    let wall = world.spawn("wall").unwrap();
    put(
        &mut world,
        wall,
        "transform",
        "position = [0.0, 100.0, -60.0]",
    );
    put(&mut world, wall, "rigidbody", "body_type = \"static\"");
    put(
        &mut world,
        wall,
        "collider",
        "shape = \"box\"\nsize = [40.0, 40.0, 0.05]",
    );
    let mut run = Run::new(world);
    run.set_input(c, "boost", toml::Value::Boolean(true));
    let mut fastest: f32 = 0.0;
    let mut touched = false;
    for _ in 0..120 {
        run.frame(1);
        let (p, _, v) = run.body(c);
        fastest = fastest.max(v.norm());
        assert!(p.z > -60.0, "it never passes the 5 cm wall: z = {}", p.z);
        touched |= run.world.view(c, FLIGHT_STATE).bool("contact", false);
    }
    let state = run.world.view(c, FLIGHT_STATE);
    eprintln!(
        "boost {fastest:.1} m/s ({:.2} m a step) into a 5 cm wall: stopped at z = {:.3}",
        fastest * STEP as f32,
        run.body(c).0.z
    );
    assert!(
        fastest * (STEP as f32) > 2.0,
        "more than 2 m a step: {fastest}"
    );
    assert!(touched, "it reported the touch");
    assert_eq!(state.i64("contact_entity", -1), wall.raw() as i64);
}

#[test]
fn a_craft_steered_toward_another_follows_it() {
    let mut world = FlintWorld::new();
    let lead = craft(&mut world, "lead", [0.0, 100.0, 0.0], "");
    let wing = craft(&mut world, "wing", [25.0, 90.0, 40.0], "max_speed = 45.0");
    let mut run = Run::new(world);
    run.frame(1);
    let mut farthest_late: f32 = 0.0;
    let frames = (30.0 / STEP) as u32;
    for i in 0..frames {
        let t = i as f64 * STEP;
        // The leader weaves: a climbing turn one way, a dive the other
        let s = (t * 0.4).sin();
        run.stick(lead, [0.4 * (t * 0.25).cos(), 0.6 * s, 0.0]);
        // The wingman's script: steer at a point 15 m behind the leader,
        // throttle by how far it is
        let (lp, lq, _) = run.body(lead);
        let (wp, _, _) = run.body(wing);
        let aim = lp + lq * V3::new(0.0, 0.0, 15.0);
        run.set_input(
            wing,
            "steer_toward",
            vec3([aim.x as f64, aim.y as f64, aim.z as f64]),
        );
        run.set_input(wing, "steering", toml::Value::Boolean(true));
        let gap = (aim - wp).norm();
        run.set_input(
            wing,
            "throttle",
            f(((gap - 5.0) / 20.0).clamp(-1.0, 1.0) as f64),
        );
        run.frame(1);
        if t > 15.0 {
            farthest_late = farthest_late.max((lp - wp).norm());
        }
    }
    let (lp, _, _) = run.body(lead);
    let (wp, _, _) = run.body(wing);
    eprintln!(
        "after 30 s the wingman is {:.1} m off, at most {farthest_late:.1} in the last 15 s",
        (lp - wp).norm()
    );
    assert!(farthest_late < 40.0, "it kept up: {farthest_late} m");
    // The steer was let go after each frame: the stick's pitch and yaw at 0
    let stick = run.world.view(wing, FLIGHT_INPUT).vec3("stick", [9.0; 3]);
    assert_eq!(&stick[..2], &[0.0, 0.0]);
    assert!(!run.world.view(wing, FLIGHT_INPUT).bool("steering", true));
}

#[test]
fn the_steer_turns_toward_the_point_and_settles_on_it() {
    let tuning = Tuning::default();
    let q = Quat::identity();
    let (s, angle) = steer_stick(&tuning, V3::zeros(), &q, V3::new(10.0, 0.0, -10.0), 0.0);
    assert!(
        s[1] > 0.5 && s[0].abs() < 1e-6,
        "right of the nose: yaw right {s:?}"
    );
    assert!((angle.to_degrees() - 45.0).abs() < 1e-3);
    let (s, _) = steer_stick(&tuning, V3::zeros(), &q, V3::new(0.0, 1.0, -100.0), 0.0);
    assert!(
        s[0] > 0.0 && s[0] < 0.2,
        "a little above: a little pitch {s:?}"
    );
    let (s, angle) = steer_stick(&tuning, V3::zeros(), &q, V3::new(0.0, 0.0, -50.0), 0.3);
    assert_eq!(s, [0.0, 0.0, 0.3], "dead ahead: nothing, the roll kept");
    assert_eq!(angle, 0.0);
}

#[test]
fn the_mouse_stick_has_a_dead_zone_a_range_and_a_curve() {
    let tuning = Tuning::default();
    let screen = (1280.0, 720.0);
    assert_eq!(mouse_stick(&tuning, (640.0, 360.0), screen), [0.0, 0.0]);
    // Inside the dead zone (4% of 0.6 half-heights: 8.6 px)
    assert_eq!(mouse_stick(&tuning, (648.0, 360.0), screen), [0.0, 0.0]);
    // Full right at the range, and beyond it
    let full = mouse_stick(&tuning, (640.0 + 0.6 * 360.0, 360.0), screen);
    assert!((full[1] - 1.0).abs() < 1e-5 && full[0] == 0.0, "{full:?}");
    assert_eq!(mouse_stick(&tuning, (1280.0, 360.0), screen)[1], 1.0);
    // Up is pitch up; half way is under half (the curve)
    let half = mouse_stick(&tuning, (640.0, 360.0 - 0.3 * 360.0), screen);
    assert!(half[0] > 0.25 && half[0] < 0.4, "{half:?}");
}

#[test]
fn a_player_craft_reads_its_actions_and_the_mouse() {
    let mut world = FlintWorld::new();
    let c = craft(&mut world, "craft", [0.0, 100.0, 0.0], "");
    world
        .set_field(
            c,
            FLIGHT_CONTROLLER,
            "pilot",
            toml::Value::String("player".into()),
        )
        .unwrap();
    world
        .set_field(c, FLIGHT_CONTROLLER, "actions", table("thrust = \"go\""))
        .unwrap();
    let mut run = Run::new(world);
    let key = |k| flint_runtime::parse_key_code(k).unwrap();
    run.input.bind_action("go", vec![key("KeyW")]);
    run.input.bind_action("roll", vec![key("KeyE")]);
    run.input.process_key_down(key("KeyW"));
    run.input.process_key_down(key("KeyE"));
    run.input.set_screen_size(1280.0, 720.0);
    run.input.process_mouse_move(640.0, 360.0);
    run.frame(1);
    let input = run.world.view(c, FLIGHT_INPUT);
    assert_eq!(input.f32("throttle", 0.0), 1.0);
    assert_eq!(
        input.vec3("stick", [9.0; 3]),
        [0.0, 0.0, 1.0],
        "the pointer hasn't moved: no mouse stick"
    );
    // The pointer up and right of the centre: pitch up and yaw right
    run.input.process_mouse_move(900.0, 100.0);
    run.frame(1);
    let s = run.world.view(c, FLIGHT_INPUT).vec3("stick", [0.0; 3]);
    assert!(s[0] > 0.5 && s[1] > 0.5 && s[2] == 1.0, "{s:?}");
}

#[test]
fn the_bank_child_rolls_into_a_yaw_and_back() {
    let mut world = FlintWorld::new();
    let c = craft(&mut world, "craft", [0.0, 100.0, 0.0], "");
    let model = world.spawn("craft_model").unwrap();
    put(
        &mut world,
        model,
        "transform",
        "rotation = [0.0, 180.0, 0.0]",
    );
    world.set_parent(model, c).unwrap();
    let mut run = Run::new(world);
    run.stick(c, [0.0, 1.0, 0.0]);
    run.seconds(1.0);
    let q = run
        .world
        .get_transform(model)
        .unwrap()
        .rotation_quat
        .unwrap();
    let q = Quat::new_normalize(flint_physics::rapier::prelude::nalgebra::Quaternion::new(
        q[3], q[0], q[1], q[2],
    ));
    let rest = Quat::from_euler_angles(0.0, std::f32::consts::PI, 0.0);
    let roll = (rest.inverse() * q).scaled_axis();
    assert!(
        (roll.z.to_degrees() + 35.0).abs() < 0.5,
        "banked 35 degrees right: {roll:?}"
    );
    run.stick(c, [0.0; 3]);
    run.seconds(1.0);
    let q = run
        .world
        .get_transform(model)
        .unwrap()
        .rotation_quat
        .unwrap();
    let back = Quat::new_normalize(flint_physics::rapier::prelude::nalgebra::Quaternion::new(
        q[3], q[0], q[1], q[2],
    ));
    assert!(
        back.angle_to(&rest).to_degrees() < 0.1,
        "level again, on its own rotation"
    );
}

// --- The camera -----------------------------------------------------------

/// A craft with a flight camera.
fn followed(world: &mut FlintWorld, camera: &str) -> EntityId {
    let c = craft(world, "craft", [0.0, 100.0, 0.0], "");
    put(world, c, FLIGHT_CAMERA, camera);
    c
}

/// The camera's up as the player builds it from the eye's roll
/// (`apply_camera_overrides`).
fn up_of(eye: &Eye) -> V3 {
    let pos = V3::new(eye.position.x, eye.position.y, eye.position.z);
    let target = V3::new(eye.target.x, eye.target.y, eye.target.z);
    let look = (target - pos).normalize();
    let right = look.cross(&V3::y()).normalize();
    let base = right.cross(&look);
    base * eye.roll.cos() + right * eye.roll.sin()
}

#[test]
fn the_camera_sits_behind_and_above_and_the_game_is_played_as_the_craft() {
    let mut world = FlintWorld::new();
    let c = followed(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(2.0);
    let eye = run.eye().expect("the flight camera placed the eye");
    let (p, _, _) = run.body(c);
    assert!((eye.position.x - p.x).abs() < 0.01, "{eye:?}");
    assert!(
        (eye.position.y - (p.y + 2.6)).abs() < 0.05,
        "2.6 m above: {eye:?}"
    );
    assert!(
        eye.position.z > p.z + 11.0 && eye.position.z < p.z + 12.5,
        "11 m behind and the speed's pull: {eye:?} {p:?}"
    );
    assert!(eye.target.z < p.z - 29.0, "30 m along the nose: {eye:?}");
    assert!(eye.roll.abs() < 1e-4, "level");
    assert_eq!(run.resources.get::<PlayerView>().unwrap().player, Some(c));
}

#[test]
fn the_camera_follows_a_loop_over_the_top_without_a_flip() {
    let mut world = FlintWorld::new();
    let c = followed(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(1.5);
    run.stick(c, [1.0, 0.0, 0.0]);
    let mut last: Option<V3> = None;
    let mut worst: f32 = 0.0;
    let mut inverted = false;
    for _ in 0..(4.5 / STEP) as u32 {
        run.frame(1);
        let shot = run.flight.camera().unwrap().shot.unwrap();
        let eye = run.eye().unwrap();
        let look = (shot.target - shot.position).normalize();
        // The kernel's up from the roll is the camera's, where its level
        // basis is defined
        if look.y.abs() < 0.999 {
            let flat_up = (shot.up - look * shot.up.dot(&look)).normalize();
            assert!(
                degrees_between(up_of(&eye), flat_up) < 0.01,
                "{eye:?} {shot:?}"
            );
        }
        if let Some(prev) = last {
            worst = worst.max(degrees_between(prev, shot.up));
        }
        last = Some(shot.up);
        inverted |= shot.up.y < -0.9;
    }
    eprintln!("the camera's up turned at most {worst:.2} degrees in a frame over the loop");
    assert!(inverted, "upside down over the top, with the craft");
    assert!(worst < 2.0, "never a flip: {worst} degrees in a frame");
}

#[test]
fn a_roll_turns_the_world_and_the_camera_follows_it_slower() {
    let mut world = FlintWorld::new();
    let c = followed(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(1.0);
    run.stick(c, [0.0, 0.0, 1.0]);
    run.seconds(0.4);
    let shot = run.flight.camera().unwrap().shot.unwrap();
    let (_, q, _) = run.body(c);
    let craft_bank = degrees_between(q * V3::y(), V3::y());
    let camera_bank = degrees_between(shot.up, V3::y());
    assert!(
        camera_bank > 5.0 && camera_bank < craft_bank * 0.7,
        "the camera {camera_bank} behind the craft {craft_bank}"
    );
}

/// Where `at` falls on a 1280 x 720 screen seen from `eye`, with the
/// eye's roll.
fn on_screen(eye: &Eye, at: V3) -> Option<[f32; 2]> {
    let pos = V3::new(eye.position.x, eye.position.y, eye.position.z);
    let target = V3::new(eye.target.x, eye.target.y, eye.target.z);
    let look = (target - pos).normalize();
    let up = up_of(eye);
    let right = look.cross(&up);
    let d = at - pos;
    let depth = d.dot(&look);
    if depth < 0.5 {
        return None;
    }
    let focal = 360.0 / (eye.fov.unwrap_or(60.0).to_radians() * 0.5).tan();
    Some([
        640.0 + focal * d.dot(&right) / depth,
        360.0 - focal * d.dot(&up) / depth,
    ])
}

/// The median frame-to-frame jitter of a screen path (`|s[k] - 2 s[k-1] +
/// s[k-2]|`), as the vehicle's test reads it.
fn median_jitter(path: &[[f32; 2]]) -> f32 {
    let mut jitter: Vec<f32> = path
        .windows(3)
        .map(|w| {
            let x = w[2][0] - 2.0 * w[1][0] + w[0][0];
            let y = w[2][1] - 2.0 * w[1][1] + w[0][1];
            (x * x + y * y).sqrt()
        })
        .collect();
    jitter.sort_by(f32::total_cmp);
    jitter[jitter.len() / 2]
}

#[test]
fn at_144_hz_the_craft_holds_still_in_the_camera_and_the_world_moves_on_every_frame() {
    /// Three seconds of 1/144 s frames from a real accumulator, the craft
    /// boosting in a climbing turn past a pillar: the craft's and the
    /// pillar's paths on the screen as drawn (after the first second).
    fn fly(between: bool) -> (Vec<[f32; 2]>, Vec<[f32; 2]>) {
        let mut world = FlintWorld::new();
        let c = followed(&mut world, "");
        let pillar = world.spawn("pillar").unwrap();
        put(
            &mut world,
            pillar,
            "transform",
            "position = [-30.0, 100.0, -160.0]",
        );
        let mut run = Run::new(world);
        run.set_input(c, "boost", toml::Value::Boolean(true));
        run.stick(c, [0.15, -0.2, 0.0]);
        let frame = 1.0 / 144.0;
        let mut carried = 0.0f64;
        let (mut craft_path, mut pillar_path) = (Vec::new(), Vec::new());
        let pillar_at = V3::new(-30.0, 100.0, -160.0);
        for i in 0..(3.0 / frame) as u32 {
            carried += frame;
            let steps = (carried / STEP + 1e-9).floor() as u32;
            carried -= steps as f64 * STEP;
            run.frame_drawn(steps, between.then_some(carried / STEP));
            if i < 144 {
                continue;
            }
            let eye = run.eye().expect("an eye");
            let drawn = run.world.drawn_position(c).unwrap();
            let drawn = V3::new(drawn.x, drawn.y, drawn.z);
            if let (Some(a), Some(b)) = (on_screen(&eye, drawn), on_screen(&eye, pillar_at)) {
                craft_path.push(a);
                pillar_path.push(b);
            }
        }
        (craft_path, pillar_path)
    }
    let (stepped_craft, stepped_pillar) = fly(false);
    let (drawn_craft, drawn_pillar) = fly(true);
    let (craft_before, craft_after) = (median_jitter(&stepped_craft), median_jitter(&drawn_craft));
    let (pillar_before, pillar_after) =
        (median_jitter(&stepped_pillar), median_jitter(&drawn_pillar));
    eprintln!(
        "over {} frames: the craft {craft_before:.3} px stepped, {craft_after:.3} drawn between \
         steps; the pillar {pillar_before:.3} / {pillar_after:.3}",
        drawn_craft.len()
    );
    assert!(
        drawn_craft.len() > 250,
        "the craft was in the shot: {}",
        drawn_craft.len()
    );
    assert!(
        craft_after < 0.05,
        "the craft holds still in the shot: {craft_after} px"
    );
    assert!(
        pillar_before > 1.0,
        "stepped, the world judders past: {pillar_before} px"
    );
    assert!(
        pillar_after < 0.5,
        "drawn between steps, under half a pixel: {pillar_after} px"
    );
}

#[test]
fn the_modifiers_last_a_frame_and_release_hands_the_shot_back() {
    let mut world = FlintWorld::new();
    let c = followed(&mut world, "");
    let mut run = Run::new(world);
    run.seconds(1.0);
    run.world
        .set_field(c, FLIGHT_CAMERA, "fov_kick", f(10.0))
        .unwrap();
    run.frame(0);
    let kicked = run.eye().unwrap().fov.unwrap();
    run.frame(0);
    let plain = run.eye().unwrap().fov.unwrap();
    assert!((kicked - plain - 10.0).abs() < 1e-3, "{kicked} {plain}");
    assert_eq!(
        CameraModifiers::read(&run.world, c),
        CameraModifiers::default()
    );
    run.world
        .set_field(c, FLIGHT_CAMERA, "release", toml::Value::Boolean(true))
        .unwrap();
    run.frame(1);
    assert!(run.eye().is_none(), "released: the scripts' camera");
    run.frame(1);
    assert!(run.eye().is_some(), "and back the frame after");
}

#[test]
fn roll_for_up_is_the_kernels_inverse() {
    let pos = V3::new(1.0, 2.0, 3.0);
    for (target, up) in [
        (V3::new(1.0, 2.0, -10.0), V3::new(0.0, -1.0, 0.0)),
        (V3::new(5.0, 9.0, 0.0), V3::new(0.3, 0.2, 0.9)),
        (V3::new(-4.0, 2.5, 3.0), V3::new(0.0, 0.0, 1.0)),
    ] {
        let roll = roll_for_up(pos, target, up);
        let mut eye = Eye::looking(
            flint_core::Vec3::new(pos.x, pos.y, pos.z),
            flint_core::Vec3::new(target.x, target.y, target.z),
        );
        eye.roll = roll;
        let look = (target - pos).normalize();
        let flat = (up - look * up.dot(&look)).normalize();
        assert!(
            degrees_between(up_of(&eye), flat) < 1e-3,
            "{target:?} {up:?}"
        );
    }
}
