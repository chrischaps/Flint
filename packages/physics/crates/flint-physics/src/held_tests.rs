//! Bodies held still over ground that isn't in (#1975, [`crate::held`]):
//! a ball resting on a heightfield that goes and comes back is where it
//! was, asleep; one rolling keeps its roll; one made over a gap waits.

use super::*;

const DT: f64 = 1.0 / 60.0;

/// The ground's plan: 40 x 40 m from (-20, -20).
const PLAN: ([f32; 2], [f32; 2]) = ([-20.0, -20.0], [20.0, 20.0]);

/// A gap over the ground's plan, or none.
fn over_plan(x: f32, z: f32) -> bool {
    x >= PLAN.0[0] && x <= PLAN.1[0] && z >= PLAN.0[1] && z <= PLAN.1[1]
}

/// A shallow bowl, 2 m deep at its rim, its bottom at the plan's centre.
/// (A heightfield a few millimetres thick made no contact pair with a ball
/// at all, so the ground isn't flat.)
fn bowl(i: usize) -> f32 {
    let (c, r) = ((i % 21) as f32 - 10.0, (i / 21) as f32 - 10.0);
    0.01 * (c * c + r * r)
}

/// A 40 m heightfield from y = 0, as a streamed tile's comes in.
fn put_ground(sys: &mut PhysicsSystem, id: EntityId) {
    let field = StaticHeightfield {
        columns: 21,
        rows: 21,
        heights: (0..21 * 21).map(bowl).collect(),
        width: 40.0,
        depth: 40.0,
        origin: [PLAN.0[0], 0.0, PLAN.0[1]],
    };
    sys.register_static_heightfield(id, &field, 0.8, 0.1);
}

fn ball(world: &mut FlintWorld, name: &str, at: [f32; 3]) -> EntityId {
    let id = world.spawn(name).unwrap();
    let text = format!(
        "[transform]\nposition = [{}, {}, {}]\n\
         [rigidbody]\nbody_type = \"dynamic\"\nmass = 1.0\n\
         [collider]\nshape = \"sphere\"\nsize = [1.0, 1.0, 1.0]\nfriction = 0.8\n",
        at[0], at[1], at[2]
    );
    let table: toml::Table = toml::from_str(&text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// One step as the player's subsystem takes it: the sync-in, the hold,
/// then Rapier's step.
fn step(sys: &mut PhysicsSystem, world: &mut FlintWorld, gap: bool) {
    sys.sync_in(world);
    sys.hold_over_gaps(gap, |x, z| gap && over_plan(x, z));
    sys.step_and_publish(world, DT, &mut EventBus::new());
}

fn pose(sys: &PhysicsSystem, id: EntityId) -> ([f32; 3], [f32; 4]) {
    let rb = &sys.bodies()[sys.body_of(id).unwrap()];
    let t = rb.translation();
    let r = rb.rotation();
    ([t.x, t.y, t.z], [r.i, r.j, r.k, r.w])
}

fn asleep(sys: &PhysicsSystem, id: EntityId) -> bool {
    sys.bodies()[sys.body_of(id).unwrap()].is_sleeping()
}

/// A world with the ground in and a ball dropped on it, settled asleep.
fn resting() -> (FlintWorld, PhysicsSystem, EntityId, EntityId) {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let ground = world.spawn("tile").unwrap();
    put_ground(&mut sys, ground);
    let id = ball(&mut world, "ball", [0.3, 0.8, -0.2]);
    sys.initialize(&mut world).unwrap();
    for _ in 0..600 {
        step(&mut sys, &mut world, false);
        if asleep(&sys, id) {
            break;
        }
    }
    assert!(asleep(&sys, id), "the ball came to rest");
    (world, sys, ground, id)
}

#[test]
fn a_ball_resting_on_ground_that_goes_and_comes_back_is_where_it_was() {
    let (mut world, mut sys, ground, id) = resting();
    let rest = pose(&sys, id);

    // The tile streams out: its heightfield goes, its plan is a gap
    sys.remove_entity(ground);
    for _ in 0..600 {
        step(&mut sys, &mut world, true);
    }
    assert_eq!(pose(&sys, id), rest, "held where it rested, ten seconds on");
    assert_eq!(sys.held().collect::<Vec<_>>(), vec![id]);
    assert_eq!(sys.stats().held, 1);

    // It streams back in
    put_ground(&mut sys, ground);
    for _ in 0..120 {
        step(&mut sys, &mut world, false);
    }
    assert_eq!(sys.held().count(), 0, "let go");
    assert!(asleep(&sys, id), "asleep, as it was");
    assert_eq!(pose(&sys, id), rest, "where it was, to the bit");
    let written = world
        .view(id, flint_core::components::TRANSFORM)
        .vec3("position", [0.0; 3]);
    assert_eq!(written, rest.0, "and the world says so");

    // Still a body: a push rolls it
    sys.push(id, push::Push::Velocity([2.0, 0.0, 0.0]));
    for _ in 0..30 {
        step(&mut sys, &mut world, false);
    }
    assert!(
        pose(&sys, id).0[0] > rest.0[0] + 0.3,
        "it rolls on its ground"
    );
}

#[test]
fn without_the_hold_the_ball_falls_through_the_world() {
    let (mut world, mut sys, ground, id) = resting();
    sys.remove_entity(ground);
    for _ in 0..120 {
        step(&mut sys, &mut world, false);
    }
    assert!(pose(&sys, id).0[1] < -10.0, "{:?}", pose(&sys, id));
}

#[test]
fn a_rolling_ball_held_rolls_on_when_its_ground_is_back() {
    let (mut world, mut sys, ground, id) = resting();
    sys.push(id, push::Push::Velocity([3.0, 0.0, 0.0]));
    for _ in 0..10 {
        step(&mut sys, &mut world, false);
    }
    let before = sys.velocity(id).unwrap();
    let at = pose(&sys, id);
    sys.remove_entity(ground);
    for _ in 0..60 {
        step(&mut sys, &mut world, true);
    }
    assert_eq!(pose(&sys, id), at, "held mid-roll");
    assert_eq!(sys.velocity(id).unwrap(), before, "its roll kept");
    put_ground(&mut sys, ground);
    for _ in 0..30 {
        step(&mut sys, &mut world, false);
    }
    let after = pose(&sys, id).0;
    assert!(after[0] > at.0[0] + 0.5, "rolled on: {after:?}");
    assert!(after[1] > 0.4 && after[1] < 1.0, "on its ground: {after:?}");
}

#[test]
fn a_ball_made_over_a_gap_waits_for_its_ground() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let ground = world.spawn("tile").unwrap();
    let id = ball(&mut world, "ball", [0.0, 2.0, 0.0]);
    sys.initialize(&mut world).unwrap();
    for _ in 0..60 {
        step(&mut sys, &mut world, true);
    }
    assert_eq!(pose(&sys, id).0, [0.0, 2.0, 0.0], "never fell");
    put_ground(&mut sys, ground);
    for _ in 0..120 {
        step(&mut sys, &mut world, false);
    }
    let y = pose(&sys, id).0[1];
    assert!((y - 0.5).abs() < 0.02, "dropped onto it: {y}");
}

#[test]
fn a_body_off_every_gap_is_never_touched() {
    let (mut world, mut sys, _, id) = resting();
    let rest = pose(&sys, id);
    for _ in 0..60 {
        sys.sync_in(&mut world);
        sys.hold_over_gaps(true, |x, _| x > 100.0);
        sys.step_and_publish(&mut world, DT, &mut EventBus::new());
    }
    assert_eq!(sys.held().count(), 0);
    assert_eq!(pose(&sys, id), rest);
}
