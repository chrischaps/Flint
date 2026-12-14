//! A script moves a dynamic body (#1650): a transform written since the
//! last step (a `set_position`, a `set_rotation`) puts the body there at
//! the next step's sync-in, keeping its velocity, where before the step's
//! write-back put it straight back. A write to anything else of the
//! entity moves nothing, and the body's own write-back is never read as
//! a script's.

use crate::sync::ColliderRereads;
use crate::{PhysicsSystem, Push};
use flint_core::EntityId;
use flint_ecs::FlintWorld;
use flint_runtime::EventBus;
use rapier3d::prelude::*;

const DT: f64 = 1.0 / 60.0;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    for (component, data) in text.parse::<toml::Table>().unwrap() {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

fn steps(sys: &mut PhysicsSystem, world: &mut FlintWorld, n: usize) {
    let mut bus = EventBus::new();
    for _ in 0..n {
        sys.fixed_update(world, DT, &mut bus).unwrap();
    }
}

fn set(world: &mut FlintWorld, id: EntityId, component: &str, field: &str, value: &str) {
    let value: toml::Value =
        toml::from_str::<toml::Table>(&format!("v = {value}")).unwrap()["v"].clone();
    world.set_field(id, component, field, value).unwrap();
}

fn body(sys: &PhysicsSystem, id: EntityId) -> &RigidBody {
    sys.physics_world
        .get_rigid_body(sys.sync.body_map[&id])
        .unwrap()
}

fn pos(world: &FlintWorld, id: EntityId) -> [f32; 3] {
    let p = world.get_transform(id).unwrap().position;
    [p.x, p.y, p.z]
}

fn near(a: [f32; 3], b: [f32; 3], tol: f32) -> bool {
    a.iter().zip(b).all(|(x, y)| (x - y).abs() < tol)
}

const FLOOR: &str = "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
                     [collider]\nshape = \"box\"\nsize = [40, 1, 40]\n";

const CRATE: &str = "[transform]\nposition = [0, 0.5, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
                     [collider]\nshape = \"box\"\nsize = [1, 1, 1]\n";

fn ball_at(y: f32) -> String {
    format!(
        "[transform]\nposition = [0, {y}, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n"
    )
}

// ----------------------------------------------------------------------
// Done when: a script can place a dynamic body and zero its velocity
// ----------------------------------------------------------------------

#[test]
fn a_falling_ball_put_back_up_and_stopped_starts_again_from_rest_there() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "ball", &ball_at(100.0));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 60);
    assert!(pos(&world, id)[1] < 96.0, "it fell: {:?}", pos(&world, id));

    // A respawn: there, at rest
    set(&mut world, id, "transform", "position", "[5, 100, 2]");
    sys.push(id, Push::Velocity([0.0; 3]));
    sys.push(id, Push::AngularVelocity([0.0; 3]));
    steps(&mut sys, &mut world, 1);
    // One step's fall from rest (semi-implicit: g dt²), not a second's
    let fell = 9.81 * (DT * DT) as f32;
    let p = pos(&world, id);
    assert!(near(p, [5.0, 100.0 - fell, 2.0], 1e-4), "placed: {p:?}");
    assert_eq!(sys.sync.rereads.placed, 1);

    // And it falls from there as from a fresh drop: 59 more steps, the
    // same height as the first 60 from 100
    steps(&mut sys, &mut world, 59);
    let fresh = {
        let mut w = FlintWorld::new();
        let mut s = PhysicsSystem::new();
        let b = spawn(&mut w, "ball", &ball_at(100.0));
        s.initialize(&mut w).unwrap();
        steps(&mut s, &mut w, 60);
        pos(&w, b)
    };
    let p = pos(&world, id);
    assert!(
        (p[1] - fresh[1]).abs() < 1e-3,
        "{p:?} against a fresh drop {fresh:?}"
    );
}

#[test]
fn a_placed_body_keeps_its_velocity_unless_told() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "ball", &ball_at(100.0));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 60);
    let vy = body(&sys, id).linvel().y;

    // A portal: somewhere else, still falling as fast
    set(&mut world, id, "transform", "position", "[-20, 300, 0]");
    steps(&mut sys, &mut world, 1);
    let p = pos(&world, id);
    assert!(near(p, [-20.0, 300.0, 0.0], 0.5), "placed: {p:?}");
    let now = body(&sys, id).linvel().y;
    assert!(
        (now - (vy - 9.81 * DT as f32)).abs() < 1e-3,
        "velocity kept: {vy} then {now}"
    );
}

#[test]
fn a_crate_asleep_on_the_floor_lifted_falls_back_to_it() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "crate", CRATE);
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 240);
    assert!(body(&sys, id).is_sleeping(), "it went to sleep");

    set(&mut world, id, "transform", "position", "[3, 4, 1]");
    steps(&mut sys, &mut world, 1);
    assert!(!body(&sys, id).is_sleeping(), "woken by the move");
    let p = pos(&world, id);
    assert!(near(p, [3.0, 4.0, 1.0], 0.01), "lifted: {p:?}");

    steps(&mut sys, &mut world, 120);
    let p = pos(&world, id);
    assert!(near(p, [3.0, 0.5, 1.0], 0.01), "back on the floor: {p:?}");
}

#[test]
fn set_rotation_turns_a_dynamic_body() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "crate", CRATE);
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 30);
    assert!(world.get_transform(id).unwrap().rotation_quat.is_some());

    // What `set_rotation` writes: Euler degrees, the quaternion dropped
    set(&mut world, id, "transform", "rotation", "[0, 90, 0]");
    if let Some(t) = world
        .get_component_mut(id, "transform")
        .and_then(|t| t.as_table_mut())
    {
        t.remove("rotation_quat");
    }
    steps(&mut sys, &mut world, 1);
    let r = body(&sys, id).rotation();
    let (axis, angle) = r.axis_angle().unwrap();
    assert!(
        (angle.to_degrees() - 90.0).abs() < 0.5 && axis.y > 0.99,
        "turned to 90 about +Y: {axis:?} {}",
        angle.to_degrees()
    );
}

#[test]
fn a_child_body_is_placed_in_its_parent_s_space() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let group = spawn(&mut world, "group", "[transform]\nposition = [10, 0, 0]\n");
    let id = spawn(&mut world, "ball", &ball_at(50.0));
    world.set_parent(id, group).unwrap();
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 30);

    set(&mut world, id, "transform", "position", "[1, 80, 0]");
    steps(&mut sys, &mut world, 1);
    let t = body(&sys, id).translation();
    assert!(
        (t.x - 11.0).abs() < 1e-4 && (t.y - 80.0).abs() < 0.2,
        "at the group's (10, 0, 0) plus (1, 80, 0): {t:?}"
    );
}

// ----------------------------------------------------------------------
// Only a script's move is one
// ----------------------------------------------------------------------

#[test]
fn writing_anything_else_of_a_falling_body_moves_nothing() {
    let run = |write: bool| {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        spawn(&mut world, "floor", FLOOR);
        let id = spawn(&mut world, "ball", &ball_at(3.0));
        sys.initialize(&mut world).unwrap();
        for i in 0..180 {
            if write {
                // A script's own state on the body, every step; and its
                // `transform.scale`, the same value
                set(&mut world, id, "health", "hp", &format!("{i}"));
                set(&mut world, id, "transform", "scale", "[1, 1, 1]");
            }
            steps(&mut sys, &mut world, 1);
        }
        (pos(&world, id), sys.sync.rereads)
    };
    let (quiet, rereads) = run(false);
    let (written, written_rereads) = run(true);
    assert_eq!(quiet, written, "the same fall, to the bit");
    assert_eq!(rereads, ColliderRereads::default());
    assert_eq!(written_rereads.placed, 0, "{written_rereads:?}");
}

#[test]
fn a_static_or_kinematic_body_is_not_placed_this_way() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let wall = spawn(
        &mut world,
        "wall",
        "[transform]\nposition = [0, 0, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [1, 1, 1]\n",
    );
    let lift = spawn(
        &mut world,
        "lift",
        "[transform]\nposition = [5, 0, 0]\n[rigidbody]\nbody_type = \"kinematic\"\n\
         [collider]\nshape = \"box\"\nsize = [1, 1, 1]\n",
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 2);
    set(&mut world, wall, "transform", "position", "[0, 3, 0]");
    set(&mut world, lift, "transform", "position", "[5, 3, 0]");
    steps(&mut sys, &mut world, 1);
    assert_eq!(sys.sync.rereads.placed, 0);
    // A fixed body stays where it was made, as before; a kinematic one
    // follows its transform by its own pass
    assert_eq!(body(&sys, wall).translation().y, 0.0);
    assert!((body(&sys, lift).translation().y - 3.0).abs() < 1e-4);
}

// ----------------------------------------------------------------------
// A body its package draws itself (`draw_itself`, #2303): a game's ski
// package writes its skier's transform each frame where the frame shows
// it, between steps. That write is no move, and the body falls bit for
// bit as one nobody wrote
// ----------------------------------------------------------------------

#[test]
fn a_body_its_package_draws_falls_as_if_its_transform_were_never_written() {
    let run = |drawn_by_package: bool| {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        let id = spawn(&mut world, "skier", &ball_at(20.0));
        sys.initialize(&mut world).unwrap();
        sys.draw_itself(id);
        for _ in 0..30 {
            steps(&mut sys, &mut world, 1);
            if drawn_by_package {
                // Drawn half a metre up and off to the side: where a frame
                // between two steps might show it
                let p = pos(&world, id);
                let at = format!("[{}, {}, {}]", p[0] + 0.5, p[1] + 0.5, p[2]);
                set(&mut world, id, "transform", "position", &at);
                sys.draw_between_steps(&mut world, 0.5);
                assert!(
                    world.drawn_offset(id).is_none(),
                    "its package draws it: no offset of physics' own"
                );
            }
        }
        let b = body(&sys, id);
        (*b.translation(), *b.linvel())
    };
    let (alone, written) = (run(false), run(true));
    assert_eq!(alone, written);
    assert!(alone.0.y < 19.0, "it fell: {}", alone.0.y);
}
