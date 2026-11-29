//! The world's gravity (#1774): set on the system, it is what bodies fall
//! by, a body asleep hears a change, and a cleared world is Earth's again.
//! The scene's and project's layers are `gravity.rs`'s tests; the player's
//! path end to end is flint-cli's `playtest_cli::a_scene_on_the_moon_*`.

use super::*;
use flint_runtime::EventBus;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

const DT: f64 = 1.0 / 60.0;

fn steps(sys: &mut PhysicsSystem, world: &mut FlintWorld, n: usize) {
    for _ in 0..n {
        sys.fixed_update(world, DT, &mut EventBus::new()).unwrap();
    }
}

/// How far a ball dropped from rest falls in one second (60 steps) under
/// `gravity` (`None`: the world as made).
fn first_second(gravity: Option<[f32; 3]>) -> f32 {
    let mut world = FlintWorld::new();
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0, 100, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
    );
    let mut sys = PhysicsSystem::new();
    if let Some(g) = gravity {
        sys.set_gravity(g);
    }
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 60);
    100.0 - world.get_transform(ball).unwrap().position.y
}

/// The issue's done-when: on the Moon a body falls 1.62/2 m in its first
/// second. Rapier's step is semi-implicit (velocity first), so 60 steps fall
/// g dt² (1 + 2 + .. + 60) = g x 0.5083, a step's worth more than g / 2;
/// the ratio to Earth's fall is the ratio of the gravities exactly.
#[test]
fn on_the_moon_a_body_falls_half_of_1_62_metres_in_its_first_second() {
    let earth = first_second(None);
    let moon = first_second(Some([0.0, -1.62, 0.0]));
    let stepped = |g: f32| g * (60.0 * 61.0 / 2.0) / 3600.0;
    eprintln!("first second: earth {earth:.4} m, moon {moon:.4} m");
    assert!((earth - stepped(9.81)).abs() < 1e-3, "earth {earth}");
    assert!((moon - stepped(1.62)).abs() < 1e-3, "moon {moon}");
    assert!((moon - 1.62 / 2.0).abs() < 0.02, "moon {moon} against 0.81");
    assert!(
        (moon / earth - 1.62 / 9.81).abs() < 1e-4,
        "{moon} / {earth}"
    );
}

/// Gravity turned sideways wakes a ball that had gone to sleep on the
/// floor, and it rolls the way it now falls.
#[test]
fn a_sleeping_ball_rolls_off_when_gravity_turns_sideways() {
    let mut world = FlintWorld::new();
    spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [100, 1, 100]\n",
    );
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0, 0.25, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 180);
    let handle = sys.body_of(ball).unwrap();
    assert!(sys.bodies()[handle].is_sleeping(), "settled and asleep");

    sys.set_gravity([-4.0, -9.81, 0.0]);
    assert!(!sys.bodies()[handle].is_sleeping(), "woken by the change");
    steps(&mut sys, &mut world, 60);
    let x = world.get_transform(ball).unwrap().position.x;
    // A rolling ball takes 5/7 of the pull: 2.86 m/s², about 1.4 m a second
    assert!(x < -1.0, "rolled {x} m along -x");

    // The same gravity again changes nothing and wakes nothing
    steps(&mut sys, &mut world, 1);
    sys.set_gravity([-4.0, -9.81, 0.0]);
    assert_eq!(sys.gravity(), Vector::new(-4.0, -9.81, 0.0));
}

/// A world cleared for the next scene falls at Earth's again, whatever the
/// last scene or its scripts set.
#[test]
fn a_cleared_world_is_earths_again() {
    let mut sys = PhysicsSystem::new();
    sys.set_gravity([0.0, -1.62, 0.0]);
    assert_eq!(sys.gravity().y, -1.62);
    sys.clear();
    let [x, y, z] = gravity::EARTH;
    assert_eq!(sys.gravity(), Vector::new(x, y, z));
}
