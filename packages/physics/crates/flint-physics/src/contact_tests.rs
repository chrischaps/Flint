//! What a contact's start says (#1772): `GameEvent::CollisionStarted`'s
//! point, normal and impulse, read from the step that began it.
//!
//! The issue's done-when is a ball dropped from two heights reading a
//! larger impulse from the higher. Each drop here is a 1 kg ball 0.2 m
//! across onto a static floor whose top is at y = 0; with no restitution the
//! floor takes the ball's whole speed in the first step, so the impulse is
//! about m v = m sqrt(2 g h).

use super::*;
use flint_runtime::{Contact, EventBus};

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

const RADIUS: f32 = 0.1;
const G: f32 = 9.81;

/// One drop's first contact with the floor.
struct Hit {
    ball: EntityId,
    floor: EntityId,
    /// The event's two entities, in its order
    a: EntityId,
    contact: Contact,
    /// How fast the ball was falling the step before it touched, m/s
    speed: f32,
}

impl Hit {
    /// The normal as the ball's script reads it: pushing the ball away
    /// from the floor.
    fn ball_normal(&self) -> [f32; 3] {
        if self.a == self.ball {
            self.contact.flipped().normal
        } else {
            self.contact.normal
        }
    }
}

/// Drops the ball's bottom from `height` over the floor (at `x`, `z`),
/// with `extra` lines under the ball's `[collider]`, and returns the first
/// `CollisionStarted` between the two.
fn drop_from(height: f32, x: f32, z: f32, extra: &str) -> Hit {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let floor = spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 20]\n",
    );
    let from = height + RADIUS;
    let d = RADIUS * 2.0;
    let ball = spawn(
        &mut world,
        "ball",
        &format!(
            "[transform]\nposition = [{x}, {from}, {z}]\n[rigidbody]\nbody_type = \"dynamic\"\n\
             mass = 1.0\n[collider]\nshape = \"sphere\"\nsize = [{d}, {d}, {d}]\n{extra}"
        ),
    );
    sys.initialize(&mut world).unwrap();

    let mut last = from;
    let mut speed = 0.0;
    for _ in 0..600 {
        let mut bus = EventBus::new();
        sys.fixed_update(&mut world, 1.0 / 60.0, &mut bus).unwrap();
        for event in bus.drain() {
            if let GameEvent::CollisionStarted {
                entity_a,
                entity_b,
                contact,
            } = event
            {
                assert!(
                    [entity_a, entity_b].contains(&ball) && [entity_a, entity_b].contains(&floor)
                );
                let contact = contact.expect("a contact physics made is measured");
                return Hit {
                    ball,
                    floor,
                    a: entity_a,
                    contact,
                    speed,
                };
            }
        }
        let y = world.get_transform(ball).unwrap().position.y;
        speed = (last - y) * 60.0;
        last = y;
    }
    panic!("the ball dropped from {height} m never touched the floor");
}

// ----------------------------------------------------------------------
// Done when: a ball dropped from two heights reads a larger impulse for the
// higher
// ----------------------------------------------------------------------

#[test]
fn a_ball_dropped_from_higher_hits_harder() {
    let low = drop_from(0.5, 0.0, 0.0, "");
    let high = drop_from(2.0, 0.0, 0.0, "");
    eprintln!(
        "0.5 m: {:.3} N s at {:.2} m/s; 2 m: {:.3} N s at {:.2} m/s",
        low.contact.impulse, low.speed, high.contact.impulse, high.speed
    );
    assert!(
        high.contact.impulse > low.contact.impulse * 1.7,
        "2 m read {:.3} N s, 0.5 m {:.3}: four times the height is twice the speed",
        high.contact.impulse,
        low.contact.impulse
    );
    // A 1 kg ball with no bounce gives the floor its whole momentum, which
    // grows a step's g dt more before the solve stops it
    for (h, hit) in [(0.5, &low), (2.0, &high)] {
        let v = (2.0 * G * h).sqrt();
        let j = hit.contact.impulse;
        assert!(
            (j - v).abs() < 0.12 * v,
            "from {h} m: {j:.3} N s, against m v = {v:.3}"
        );
    }
}

#[test]
fn a_bouncier_ball_takes_more_impulse_by_one_plus_e() {
    let dead = drop_from(1.0, 0.0, 0.0, "");
    let bouncy = drop_from(
        1.0,
        0.0,
        0.0,
        "restitution = 0.8\nrestitution_combine = \"max\"\n",
    );
    let ratio = bouncy.contact.impulse / dead.contact.impulse;
    eprintln!(
        "dead {:.3} N s, bouncy {:.3}: ratio {ratio:.3}",
        dead.contact.impulse, bouncy.contact.impulse
    );
    // The floor stops the dead ball and sends the bouncy one back up at
    // 0.8 of its speed: (1 + e) the impulse
    assert!(
        (ratio - 1.8).abs() < 0.15,
        "ratio {ratio:.3}, not 1 + e = 1.8"
    );
}

#[test]
fn the_point_is_under_the_ball_and_the_normal_pushes_each_side_away() {
    let hit = drop_from(1.0, 1.5, -2.0, "");
    let [x, y, z] = hit.contact.point;
    assert!(
        (x - 1.5).abs() < 1e-3 && (z + 2.0).abs() < 1e-3 && y.abs() < 0.05,
        "point ({x:.4}, {y:.4}, {z:.4}): not the floor's top under the ball"
    );
    // The ball is pushed up, off the floor; the floor down, off the ball
    let [nx, ny, nz] = hit.ball_normal();
    assert!(
        nx.abs() < 1e-4 && (ny - 1.0).abs() < 1e-4 && nz.abs() < 1e-4,
        "the ball's normal ({nx}, {ny}, {nz}) isn't straight up"
    );
    // The event's own normal is from its entity_a towards entity_b
    let towards_b = hit.contact.normal[1];
    let a_is_floor = hit.a == hit.floor;
    assert_eq!(
        towards_b > 0.0,
        a_is_floor,
        "the event's normal isn't a to b"
    );
}

/// What asking every collider for contact-force events costs (#1772):
/// 400 balls settled in a heap on a floor, so most steps have hundreds of
/// touching pairs and no start waiting. Run with `--ignored --release
/// --nocapture`; compare against a build without `CONTACT_FORCE_EVENTS` in
/// `sync.rs`.
#[test]
#[ignore]
fn contact_cost() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [6, 1, 6]\n",
    );
    for i in 0..400 {
        let (x, z, y) = (
            (i % 20) as f32 * 0.25 - 2.4,
            ((i / 20) % 20) as f32 * 0.25 - 2.4,
            0.2,
        );
        spawn(
            &mut world,
            &format!("ball_{i}"),
            &format!(
                "[transform]\nposition = [{x}, {y}, {z}]\n[rigidbody]\nbody_type = \"dynamic\"\n\
                 [collider]\nshape = \"sphere\"\nsize = [0.2, 0.2, 0.2]\n"
            ),
        );
    }
    sys.initialize(&mut world).unwrap();
    let mut bus = EventBus::new();
    for _ in 0..120 {
        sys.fixed_update(&mut world, 1.0 / 60.0, &mut bus).unwrap();
    }
    bus.drain();
    let mut times = Vec::new();
    for _ in 0..5 {
        let start = std::time::Instant::now();
        for _ in 0..300 {
            sys.fixed_update(&mut world, 1.0 / 60.0, &mut bus).unwrap();
        }
        times.push(start.elapsed().as_secs_f64() * 1e6 / 300.0);
        bus.drain();
    }
    times.sort_by(f64::total_cmp);
    let pairs = sys
        .physics_world
        .narrow_phase
        .contact_pairs()
        .filter(|p| p.has_any_active_contact)
        .count();
    eprintln!("contact_cost: {pairs} touching pairs, a step {:.1} us (median of 5 x 300; runs {times:.1?})", times[2]);
}
