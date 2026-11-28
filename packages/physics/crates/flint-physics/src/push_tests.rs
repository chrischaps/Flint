//! A body's push from a script (#1761): queued, then applied at the next
//! step's sync-in, after the step's new bodies are made. A ball spawned
//! and thrown before its first step flies ballistically, a falling body's
//! velocity reads g·t, pushes apply in the order asked, and one on an
//! entity with no body is dropped.

use crate::{PhysicsSystem, Push};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_runtime::EventBus;

const DT: f64 = 1.0 / 60.0;
const G: f32 = 9.81;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    for (component, data) in text.parse::<toml::Table>().unwrap() {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// A dynamic ball of 0.25 m radius at `y`, far from anything.
fn ball(world: &mut FlintWorld, name: &str, y: f32) -> EntityId {
    spawn(
        world,
        name,
        &format!(
            "[transform]\nposition = [0.0, {y}, 0.0]\n\
             [rigidbody]\nbody_type = \"dynamic\"\n\
             [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n"
        ),
    )
}

fn steps(sys: &mut PhysicsSystem, world: &mut FlintWorld, n: usize) {
    let mut bus = EventBus::new();
    for _ in 0..n {
        sys.fixed_update(world, DT, &mut bus).unwrap();
    }
}

fn close(a: [f32; 3], b: [f32; 3], tolerance: f32) -> bool {
    (0..3).all(|i| (a[i] - b[i]).abs() <= tolerance)
}

fn position(world: &FlintWorld, id: EntityId) -> [f32; 3] {
    let p = world.get_transform(id).unwrap().position;
    [p.x, p.y, p.z]
}

/// The issue's case: a ball spawned after the scene started and given a
/// velocity before its first step (its body is made at that step's
/// sync-in, then pushed) flies on the integrator's parabola. Horizontally
/// it is exactly `v t`; vertically Rapier's semi-implicit step is the
/// parabola launched at `vy - g dt / 2`.
#[test]
fn a_ball_spawned_and_thrown_before_its_first_step_flies_ballistically() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let id = ball(&mut world, "ball", 10.0);
    sys.push(id, Push::Velocity([3.0, 4.0, -1.0]));
    assert!(sys.velocity(id).is_none(), "no body until the step");

    steps(&mut sys, &mut world, 60);
    let t = 1.0;
    let vy = 4.0 - G * DT as f32 / 2.0;
    let expected = [3.0 * t, 10.0 + vy * t - G * t * t / 2.0, -t];
    let at = position(&world, id);
    assert!(
        close(at, expected, 1e-3),
        "at {at:?}, ballistics {expected:?}"
    );
    let v = sys.velocity(id).unwrap();
    assert!(
        close(v, [3.0, 4.0 - G * t, -1.0], 1e-4),
        "velocity {v:?} after {t} s"
    );
}

/// `get_velocity`'s source: a body dropped from rest reads g·t at every
/// step, exactly, as the semi-implicit step adds g dt each time.
#[test]
fn a_falling_bodys_velocity_reads_g_t() {
    let mut world = FlintWorld::new();
    let id = ball(&mut world, "drop", 50.0);
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    for n in 1..=90 {
        steps(&mut sys, &mut world, 1);
        let t = n as f32 * DT as f32;
        let v = sys.velocity(id).unwrap();
        assert!(close(v, [0.0, -G * t, 0.0], 1e-4), "{v:?} at t = {t}");
    }
}

/// An impulse changes the velocity by the impulse over the body's mass
/// (Rapier's, whatever `rigidbody.mass` says, #1762), and a turning
/// impulse spins it; `set_angular_velocity`'s source sets a spin outright.
#[test]
fn an_impulse_changes_velocity_by_impulse_over_mass() {
    let mut world = FlintWorld::new();
    let id = ball(&mut world, "kicked", 50.0);
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let body = sys.bodies().get(sys.body_of(id).unwrap()).unwrap();
    let mass = body.mass();
    assert!(mass > 0.0);
    sys.push(id, Push::Impulse([2.0 * mass, 0.0, 0.0]));
    steps(&mut sys, &mut world, 1);
    let v = sys.velocity(id).unwrap();
    assert!(close(v, [2.0, -G * DT as f32, 0.0], 1e-4), "{v:?}");

    sys.push(id, Push::TorqueImpulse([0.0, 1.0, 0.0]));
    steps(&mut sys, &mut world, 1);
    let w = sys.angular_velocity(id).unwrap();
    assert!(
        w[1] > 0.1 && w[0].abs() < 1e-5 && w[2].abs() < 1e-5,
        "{w:?}"
    );

    sys.push(id, Push::AngularVelocity([0.0, 0.0, 3.0]));
    steps(&mut sys, &mut world, 1);
    let w = sys.angular_velocity(id).unwrap();
    assert!(close(w, [0.0, 0.0, 3.0], 1e-4), "{w:?}");
}

/// Pushes asked in one frame apply in the order asked: a velocity then an
/// impulse is the velocity plus the kick; an impulse then a velocity is
/// the velocity alone.
#[test]
fn pushes_apply_in_the_order_asked() {
    let mut world = FlintWorld::new();
    let a = ball(&mut world, "a", 50.0);
    let b = spawn(
        &mut world,
        "b",
        "[transform]\nposition = [5.0, 50.0, 0.0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mass = sys.bodies().get(sys.body_of(a).unwrap()).unwrap().mass();
    sys.push(a, Push::Velocity([1.0, 0.0, 0.0]));
    sys.push(a, Push::Impulse([mass, 0.0, 0.0]));
    sys.push(b, Push::Impulse([mass, 0.0, 0.0]));
    sys.push(b, Push::Velocity([1.0, 0.0, 0.0]));
    steps(&mut sys, &mut world, 1);
    assert!((sys.velocity(a).unwrap()[0] - 2.0).abs() < 1e-4);
    assert!((sys.velocity(b).unwrap()[0] - 1.0).abs() < 1e-4);
}

/// A push waits for a step: a frame with no step (most frames above
/// 60 Hz) leaves it queued, and a scene's teardown drops it with the
/// bodies. One on an entity with no body is skipped at the step.
#[test]
fn a_push_waits_for_a_step_and_a_scene_change_drops_it() {
    let mut world = FlintWorld::new();
    let id = ball(&mut world, "ball", 50.0);
    let lone = world.spawn("no_body").unwrap();
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    sys.push(id, Push::Velocity([4.0, 0.0, 0.0]));
    sys.push(lone, Push::Impulse([1.0, 0.0, 0.0]));
    assert!(close(sys.velocity(id).unwrap(), [0.0; 3], 0.0));
    steps(&mut sys, &mut world, 1);
    assert!((sys.velocity(id).unwrap()[0] - 4.0).abs() < 1e-4);
    assert!(sys.pushes.is_empty(), "the lone push was dropped");

    sys.push(id, Push::Velocity([9.0, 0.0, 0.0]));
    sys.clear();
    assert!(sys.pushes.is_empty(), "a new scene starts with none");
}

/// A static body has a velocity of zero; an entity with none has none.
#[test]
fn a_static_body_reads_zero_and_no_body_reads_none() {
    let mut world = FlintWorld::new();
    let floor = spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0.0, 0.0, 0.0]\n\
         [rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [4.0, 1.0, 4.0]\n",
    );
    let lone = world.spawn("lone").unwrap();
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    sys.push(floor, Push::Impulse([100.0, 0.0, 0.0]));
    steps(&mut sys, &mut world, 2);
    assert_eq!(sys.velocity(floor), Some([0.0; 3]));
    assert_eq!(sys.velocity(lone), None);
    assert_eq!(sys.angular_velocity(lone), None);
}
