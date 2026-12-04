//! What a body is touching (#1649): `PhysicsSystem::contacts_of`, read
//! where a package's fixed step reads it, inside the step's hook.
//!
//! The issue's done-when is a package's `fixed_update` reading a body's
//! current contacts: the entity, the normal and the impulse. Each scene is
//! a 1 kg ball 0.2 m across over a static floor whose top is at y = 0.

use super::*;
use flint_runtime::EventBus;

const DT: f64 = 1.0 / 60.0;
const G: f32 = 9.81;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

fn floor(world: &mut FlintWorld) -> EntityId {
    spawn(
        world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 20]\n",
    )
}

/// The ball's bottom `height` over the floor at (`x`, `z`).
fn ball(world: &mut FlintWorld, height: f32, x: f32, z: f32) -> EntityId {
    let y = height + 0.1;
    spawn(
        world,
        "ball",
        &format!(
            "[transform]\nposition = [{x}, {y}, {z}]\n[rigidbody]\nbody_type = \"dynamic\"\n\
             mass = 1.0\n[collider]\nshape = \"sphere\"\nsize = [0.2, 0.2, 0.2]\n"
        ),
    )
}

/// One fixed step whose hook reads the ball's contacts, as a package's
/// `fixed_update` does; with the step's events.
fn step_reading(
    sys: &mut PhysicsSystem,
    world: &mut FlintWorld,
    ball: EntityId,
) -> (Vec<BodyContact>, Vec<GameEvent>) {
    let mut bus = EventBus::new();
    let mut read = Vec::new();
    sys.fixed_update_with(world, DT, &mut bus, |physics, _, _| {
        read = physics.contacts_of(ball);
    })
    .unwrap();
    (read, bus.drain())
}

// ----------------------------------------------------------------------
// Done when: a package's fixed_update reads a body's current contacts
// ----------------------------------------------------------------------

#[test]
fn a_resting_ball_reads_the_floor_under_it_and_its_weight() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let floor = floor(&mut world);
    let ball = ball(&mut world, 0.0, 1.5, -2.0);
    sys.initialize(&mut world).unwrap();

    let mut read = Vec::new();
    for _ in 0..120 {
        read = step_reading(&mut sys, &mut world, ball).0;
    }
    assert_eq!(read.len(), 1, "one touch, the floor: {read:?}");
    let touch = read[0];
    assert_eq!(touch.other, floor);
    let [x, y, z] = touch.contact.point;
    assert!(
        (x - 1.5).abs() < 1e-3 && (z + 2.0).abs() < 1e-3 && y.abs() < 0.01,
        "point ({x:.4}, {y:.4}, {z:.4}): not the floor's top under the ball"
    );
    // From the ball towards the floor: down
    let [nx, ny, nz] = touch.contact.normal;
    assert!(
        nx.abs() < 1e-4 && (ny + 1.0).abs() < 1e-4 && nz.abs() < 1e-4,
        "the ball's normal ({nx}, {ny}, {nz}) isn't towards the floor"
    );
    // Holding 1 kg up for a step is m g dt
    let weight = G * DT as f32;
    eprintln!(
        "resting: {:.4} N s a step (m g dt {weight:.4})",
        touch.contact.impulse
    );
    assert!(
        (touch.contact.impulse - weight).abs() < weight * 0.05,
        "a resting ball's impulse {:.4} N s isn't its weight's {weight:.4}",
        touch.contact.impulse
    );

    // The floor reads the same touch the other way round
    let theirs = sys.contacts_of(floor);
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0].other, ball);
    assert_eq!(theirs[0].contact.point, touch.contact.point);
    assert_eq!(theirs[0].contact.normal, touch.contact.flipped().normal);
    assert_eq!(theirs[0].contact.impulse, touch.contact.impulse);
}

/// A drop, step by step as a package's hook sees it: nothing in the air;
/// the prediction (impulse 0) in the hook of the step whose solve meets
/// the floor, which is the step `CollisionStarted` is published after; the
/// impact's impulse, the event's, in the next step's hook; then the
/// weight's once it settles.
#[test]
fn a_drop_reads_the_prediction_then_the_hit_then_the_weight() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let floor = floor(&mut world);
    let ball = ball(&mut world, 1.0, 0.0, 0.0);
    sys.initialize(&mut world).unwrap();

    let mut predicted_at = None;
    let mut started: Option<(usize, f32)> = None;
    for step in 0..600 {
        let (read, events) = step_reading(&mut sys, &mut world, ball);
        match (predicted_at, started) {
            (None, _) if read.is_empty() => {}
            (None, _) => {
                assert_eq!(read.len(), 1, "step {step}: {read:?}");
                assert_eq!(read[0].other, floor);
                assert_eq!(read[0].contact.impulse, 0.0, "not met yet");
                predicted_at = Some(step);
            }
            (Some(_), None) => panic!("step {step}: predicted, and no event published"),
            (Some(_), Some((at, hit))) => {
                assert_eq!(read.len(), 1, "step {step}: the touch is held: {read:?}");
                assert_eq!(read[0].other, floor);
                let got = read[0].contact.impulse;
                if step == at + 1 {
                    eprintln!("the event read {hit:.4} N s, the next step's hook {got:.4}");
                    assert!(
                        (got - hit).abs() < 1e-5,
                        "the hook read {got:.4} N s where the event said {hit:.4}"
                    );
                }
                if step == at + 120 {
                    let weight = G * DT as f32;
                    assert!(
                        (got - weight).abs() < weight * 0.05,
                        "settled at {got:.4} N s a step, not its weight's {weight:.4}"
                    );
                    return;
                }
            }
        }
        for event in events {
            if let GameEvent::CollisionStarted { contact, .. } = event {
                assert_eq!(
                    predicted_at,
                    Some(step),
                    "the hook of the step the event is published after saw the prediction"
                );
                started = Some((step, contact.expect("measured").impulse));
            }
        }
    }
    panic!("the ball never settled on the floor");
}

#[test]
fn a_touch_lifted_off_ends_with_its_event() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    floor(&mut world);
    let ball = ball(&mut world, 0.0, 0.0, 0.0);
    sys.initialize(&mut world).unwrap();
    for _ in 0..60 {
        step_reading(&mut sys, &mut world, ball);
    }
    assert_eq!(sys.contacts_of(ball).len(), 1, "resting on the floor");

    // A package throws it up from its fixed step
    let mut bus = EventBus::new();
    sys.fixed_update_with(&mut world, DT, &mut bus, |physics, _, _| {
        let body = physics.body_of(ball).unwrap();
        physics.bodies_mut()[body].apply_impulse(vector![0.0, 6.0, 0.0], true);
    })
    .unwrap();
    let mut ended = bus
        .drain()
        .iter()
        .any(|e| matches!(e, GameEvent::CollisionEnded { .. }));
    for _ in 0..10 {
        if ended {
            break;
        }
        let (read, events) = step_reading(&mut sys, &mut world, ball);
        assert_eq!(read.len(), 1, "still touching until its end is published");
        ended = events
            .iter()
            .any(|e| matches!(e, GameEvent::CollisionEnded { .. }));
    }
    assert!(ended, "the throw never ended the touch");
    assert!(
        sys.contacts_of(ball).is_empty(),
        "ended, yet listed: {:?}",
        sys.contacts_of(ball)
    );
}

#[test]
fn a_sensor_it_sits_in_is_not_a_contact() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let floor = floor(&mut world);
    spawn(
        &mut world,
        "zone",
        "[transform]\nposition = [0, 0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [4, 1, 4]\nis_sensor = true\n",
    );
    let ball = ball(&mut world, 0.0, 0.0, 0.0);
    sys.initialize(&mut world).unwrap();
    let mut triggered = false;
    let mut read = Vec::new();
    for _ in 0..60 {
        let (r, events) = step_reading(&mut sys, &mut world, ball);
        read = r;
        triggered |= events
            .iter()
            .any(|e| matches!(e, GameEvent::TriggerEntered { .. }));
    }
    assert!(triggered, "the ball is in the zone");
    let others: Vec<EntityId> = read.iter().map(|c| c.other).collect();
    assert_eq!(others, vec![floor], "only the floor touches it");
}

/// A host's ground (a spline's road, a terrain) is its entity's, and that
/// entity reads its touches too
#[test]
fn a_ball_on_a_host_trimesh_reads_its_entity() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let road = world.spawn("road").unwrap();
    let ball = ball(&mut world, 0.0, 0.0, 0.0);
    sys.initialize(&mut world).unwrap();
    sys.register_static_trimesh(
        road,
        vec![
            [-5.0, 0.0, -5.0],
            [-5.0, 0.0, 5.0],
            [5.0, 0.0, 5.0],
            [5.0, 0.0, -5.0],
        ],
        vec![[0, 1, 2], [0, 2, 3]],
        0.5,
        0.0,
    );
    for _ in 0..60 {
        step_reading(&mut sys, &mut world, ball);
    }
    let read = sys.contacts_of(ball);
    assert_eq!(read.len(), 1, "on the road: {read:?}");
    assert_eq!(read[0].other, road);
    assert!(read[0].contact.normal[1] < -0.99, "{:?}", read[0].contact);
    let theirs = sys.contacts_of(road);
    assert_eq!(theirs.len(), 1);
    assert_eq!(theirs[0].other, ball);
    assert!(theirs[0].contact.normal[1] > 0.99);
}

/// A solid's surface (a swept road) is met from outside: a ball rests on it
/// and reads it, and one under it goes through (#1674). A mesh of nothing
/// but triangles with two corners at one point is no collider, not a panic.
#[test]
fn a_host_solid_is_met_from_outside_alone() {
    let corners = || {
        vec![
            [-5.0, 0.0, -5.0],
            [-5.0, 0.0, 5.0],
            [5.0, 0.0, 5.0],
            [5.0, 0.0, -5.0],
        ]
    };
    for (faces, rests) in [
        ([[0, 1, 2], [0, 2, 3]], true),
        ([[0, 2, 1], [0, 3, 2]], false),
    ] {
        let mut world = FlintWorld::new();
        let mut sys = PhysicsSystem::new();
        let road = world.spawn("road").unwrap();
        let ball = ball(&mut world, 0.0, 0.0, 0.0);
        sys.initialize(&mut world).unwrap();
        sys.register_static_solid(road, corners(), faces.to_vec(), 0.5, 0.0);
        for _ in 0..60 {
            step_reading(&mut sys, &mut world, ball);
        }
        let on: Vec<EntityId> = sys.contacts_of(ball).iter().map(|c| c.other).collect();
        assert_eq!(on == vec![road], rests, "faces {faces:?}: {on:?}");
    }
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let nothing = world.spawn("nothing").unwrap();
    sys.register_static_solid(nothing, corners(), vec![[0, 1, 1], [2, 2, 2]], 0.5, 0.0);
    assert!(sys.body_of(nothing).is_none());
}

#[test]
fn nothing_touches_an_entity_physics_never_made() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    floor(&mut world);
    let ball = ball(&mut world, 0.0, 0.0, 0.0);
    let lamp = world.spawn("lamp").unwrap();
    // Before the first step the ball has no body
    assert!(sys.contacts_of(ball).is_empty());
    sys.initialize(&mut world).unwrap();
    for _ in 0..30 {
        step_reading(&mut sys, &mut world, ball);
    }
    assert!(sys.contacts_of(lamp).is_empty());
    assert_eq!(sys.contacts_of(ball).len(), 1);
}
