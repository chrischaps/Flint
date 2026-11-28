//! How a contact makes one friction and one restitution from its two
//! colliders' (#1763): averaged unless either collider's
//! `friction_combine` / `restitution_combine` says otherwise, the
//! higher-priority rule of the two winning.

use super::*;
use crate::sync::COMBINE_RULES;
use flint_runtime::EventBus;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

fn steps(sys: &mut PhysicsSystem, world: &mut FlintWorld, n: usize) {
    let mut bus = EventBus::new();
    for _ in 0..n {
        sys.fixed_update(world, 1.0 / 60.0, &mut bus).unwrap();
    }
}

/// The floor's top is at y = 0.5.
const FLOOR_TOP: f32 = 0.5;
/// How far the ball's underside falls before it first meets the floor.
const DROP: f32 = 2.0;
const RADIUS: f32 = 0.25;

/// A floor with the default restitution (0), plus `extra` collider lines.
fn floor(extra: &str) -> String {
    format!(
        "[transform]\nposition = [0, 0, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 20]\n{extra}"
    )
}

/// A ball whose underside is `DROP` over the floor, plus `extra` collider
/// lines.
fn ball(extra: &str) -> String {
    let y = FLOOR_TOP + RADIUS + DROP;
    format!(
        "[transform]\nposition = [0, {y}, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [{d}, {d}, {d}]\n{extra}",
        d = RADIUS * 2.0
    )
}

/// What share of its drop the ball's underside comes back to after the
/// first bounce: the highest it gets between its first two landings.
fn first_bounce(ball_extra: &str, floor_extra: &str) -> f32 {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", &floor(floor_extra));
    let id = spawn(&mut world, "ball", &ball(ball_extra));
    sys.initialize(&mut world).unwrap();

    let underside = |world: &FlintWorld| world.get_transform(id).unwrap().position.y - RADIUS;
    let mut last = underside(&world);
    let mut rising = false;
    let mut peak = f32::MIN;
    // Three seconds: a 2 m drop lands in 0.64 s, and a bounce to 1.6 m
    // peaks 0.57 s later
    for _ in 0..180 {
        steps(&mut sys, &mut world, 1);
        let y = underside(&world);
        if y > last + 1e-5 {
            rising = true;
        }
        if rising {
            if y < last - 1e-5 {
                break; // past the top of the first bounce
            }
            peak = peak.max(y);
        }
        last = y;
    }
    assert!(rising, "the ball never came back up");
    let back = (peak - FLOOR_TOP) / DROP;
    eprintln!("first bounce [{ball_extra:?} on {floor_extra:?}]: {back:.4} of the drop");
    back
}

// ----------------------------------------------------------------------
// Done when: a ball with restitution = 0.9, restitution_combine = "max"
// on a default floor comes back to about 81% of its drop
// ----------------------------------------------------------------------

#[test]
fn a_superball_saying_max_bounces_on_its_own_restitution() {
    let back = first_bounce("restitution = 0.9\nrestitution_combine = \"max\"\n", "");
    // e = 0.9 gives e^2 = 0.81 of the drop
    assert!(
        (back - 0.81).abs() < 0.05,
        "came back to {back:.3} of its drop, not about 0.81"
    );
}

#[test]
fn unsaid_the_two_restitutions_are_averaged() {
    let back = first_bounce("restitution = 0.9\n", "");
    // (0.9 + 0) / 2 = 0.45, and 0.45^2 = 0.2025 of the drop: what Cascade met
    assert!(
        (back - 0.2025).abs() < 0.04,
        "came back to {back:.3} of its drop, not about 0.20"
    );
}

#[test]
fn either_collider_can_choose_and_the_higher_rule_wins() {
    // The floor saying `max` is enough
    let floor_max = first_bounce("restitution = 0.9\n", "restitution_combine = \"max\"\n");
    assert!(
        (floor_max - 0.81).abs() < 0.05,
        "a `max` floor: came back to {floor_max:.3}"
    );
    // `max` outranks the ball's `min`
    let outranked = first_bounce(
        "restitution = 0.9\nrestitution_combine = \"min\"\n",
        "restitution_combine = \"max\"\n",
    );
    assert!(
        (outranked - 0.81).abs() < 0.05,
        "`max` over `min`: came back to {outranked:.3}"
    );
    // `min` on its own takes the floor's 0: no bounce
    let dead = first_bounce("restitution = 0.9\nrestitution_combine = \"min\"\n", "");
    assert!(dead < 0.02, "`min` on a dead floor: came back to {dead:.3}");
}

/// How far a block slides down a 20 degree slope in two seconds. The slope
/// has the default friction (0.5); tan 20 degrees is 0.364, so a contact
/// friction over that holds the block and one under it lets it go.
fn slide(block_extra: &str) -> f32 {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(
        &mut world,
        "slope",
        "[transform]\nposition = [0, 0, 0]\nrotation = [0, 0, 20]\n\
         [rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 4]\n",
    );
    // On the slope's top face, 0.5 + 0.25 along its normal, turned with it
    let a = 20f32.to_radians();
    let (nx, ny) = (-a.sin(), a.cos());
    let id = spawn(
        &mut world,
        "block",
        &format!(
            "[transform]\nposition = [{x}, {y}, 0]\nrotation = [0, 0, 20]\n\
             [rigidbody]\nbody_type = \"dynamic\"\n\
             [collider]\nshape = \"box\"\nsize = [0.5, 0.5, 0.5]\n{block_extra}",
            x = nx * 0.76,
            y = ny * 0.76,
        ),
    );
    sys.initialize(&mut world).unwrap();
    let start = world.get_transform(id).unwrap().position;
    steps(&mut sys, &mut world, 120);
    let end = world.get_transform(id).unwrap().position;
    let (dx, dy) = (end.x - start.x, end.y - start.y);
    let moved = (dx * dx + dy * dy).sqrt();
    eprintln!("slide [{block_extra:?}]: {moved:.4} m in 2 s");
    moved
}

#[test]
fn a_block_saying_min_slides_where_the_average_holds_it() {
    // (0.3 + 0.5) / 2 = 0.4 holds; min(0.3, 0.5) = 0.3 slides
    let held = slide("friction = 0.3\n");
    let slid = slide("friction = 0.3\nfriction_combine = \"min\"\n");
    assert!(held < 0.05, "averaged, the block moved {held:.3} m");
    assert!(slid > 1.0, "with `min`, the block slid only {slid:.3} m");
}

#[test]
fn an_unknown_rule_is_reported_and_averages() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", &floor(""));
    spawn(
        &mut world,
        "ball",
        &ball("restitution = 0.9\nrestitution_combine = \"mx\"\n"),
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);

    let said = world.read_reports().snapshot();
    let lines: Vec<String> = said.iter().map(|d| d.to_string()).collect();
    assert_eq!(
        lines,
        [
            "error[bad-enum-value] entity 'ball' collider.restitution_combine: \"mx\" is not a \
          value of `restitution_combine`"
        ]
    );
    assert_eq!(
        said[0].hint.as_deref(),
        Some(
            "did you mean `max`? allowed values: average, min, multiply, max; the default \
             \"average\" is used"
        )
    );
    assert!(
        (first_bounce("restitution = 0.9\nrestitution_combine = \"mx\"\n", "") - 0.2025).abs()
            < 0.04
    );
}

#[test]
fn the_schema_lists_the_rules_the_reader_takes() {
    let schema: toml::Table =
        toml::from_str(include_str!("../../../schemas/components/collider.toml")).unwrap();
    let fields = &schema["component"]["collider"]["fields"];
    for field in ["friction_combine", "restitution_combine"] {
        let values: Vec<&str> = fields[field]["values"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v.as_str().unwrap())
            .collect();
        assert_eq!(values, COMBINE_RULES, "{field}");
        assert_eq!(
            fields[field]["default"].as_str(),
            Some("average"),
            "{field}"
        );
    }
}
