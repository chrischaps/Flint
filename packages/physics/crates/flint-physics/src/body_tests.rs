//! A body's `rigidbody` fields, and a collider's friction and restitution,
//! changed after the body was made are heard at the next step (#1773).

use super::*;
use crate::sync::ColliderRereads;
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

fn set(world: &mut FlintWorld, id: EntityId, component: &str, field: &str, value: &str) {
    let value: toml::Value =
        toml::from_str::<toml::Table>(&format!("v = {value}")).unwrap()["v"].clone();
    world.set_field(id, component, field, value).unwrap();
}

fn pos(world: &FlintWorld, id: EntityId) -> [f32; 3] {
    let p = world.get_transform(id).unwrap().position;
    [p.x, p.y, p.z]
}

fn body(sys: &PhysicsSystem, id: EntityId) -> &RigidBody {
    sys.physics_world
        .get_rigid_body(sys.sync.body_map[&id])
        .unwrap()
}

/// A floor whose top is at y = 0.
const FLOOR: &str = "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
                     [collider]\nshape = \"box\"\nsize = [40, 1, 40]\n";

/// A 1 m dynamic box resting on the floor at `x`, plus `extra` rigidbody
/// lines.
fn crate_at(x: f32, extra: &str) -> String {
    format!(
        "[transform]\nposition = [{x}, 0.5, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n{extra}\
         [collider]\nshape = \"box\"\nsize = [1, 1, 1]\n"
    )
}

/// A ball high over the floor, plus `extra` rigidbody lines.
fn ball(x: f32, extra: &str) -> String {
    format!(
        "[transform]\nposition = [{x}, 40, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n{extra}\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n"
    )
}

// ----------------------------------------------------------------------
// Done when: a resting dynamic box set to `kinematic`, moved, and set back
// to `dynamic` falls from where it was left
// ----------------------------------------------------------------------

#[test]
fn a_box_frozen_moved_and_let_go_falls_from_where_it_was_left() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "crate", &crate_at(0.0, ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 60);
    let rest = pos(&world, id);
    assert!((rest[1] - 0.5).abs() < 0.02, "resting: {rest:?}");

    // Frozen: a script now places it, and physics follows
    set(&mut world, id, "rigidbody", "body_type", "\"kinematic\"");
    steps(&mut sys, &mut world, 1);
    assert!(body(&sys, id).is_kinematic(), "the body is kinematic");
    set(&mut world, id, "transform", "position", "[3, 4, 1]");
    steps(&mut sys, &mut world, 30);
    // Held there, against gravity, for half a second
    let held = *body(&sys, id).translation();
    assert!(
        (held.x - 3.0).abs() < 1e-4 && (held.y - 4.0).abs() < 1e-4 && (held.z - 1.0).abs() < 1e-4,
        "held where it was put: {held:?}"
    );

    // Let go: it falls from there, straight down
    set(&mut world, id, "rigidbody", "body_type", "\"dynamic\"");
    steps(&mut sys, &mut world, 10);
    let falling = pos(&world, id);
    assert!(body(&sys, id).is_dynamic(), "the body is dynamic again");
    assert!(
        falling[1] < 4.0 && falling[1] > 3.0,
        "a sixth of a second into its fall: {falling:?}"
    );
    steps(&mut sys, &mut world, 120);
    let landed = pos(&world, id);
    eprintln!("rest {rest:?}, held {held:?}, landed {landed:?}");
    assert!(
        (landed[0] - 3.0).abs() < 0.02 && (landed[2] - 1.0).abs() < 0.02,
        "it lands under where it was left: {landed:?}"
    );
    assert!((landed[1] - 0.5).abs() < 0.02, "on the floor: {landed:?}");
}

#[test]
fn a_static_shelf_made_dynamic_falls_and_tells_the_nav_grid() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(
        &mut world,
        "shelf",
        "[transform]\nposition = [0, 3, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [1, 0.2, 1]\n",
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 30);
    assert_eq!(pos(&world, id)[1], 3.0, "a static shelf stays");
    let before = sys.physics_world.static_generation();

    set(&mut world, id, "rigidbody", "body_type", "\"dynamic\"");
    steps(&mut sys, &mut world, 1);
    assert_ne!(
        sys.physics_world.static_generation(),
        before,
        "the fixed colliders changed"
    );
    steps(&mut sys, &mut world, 120);
    assert!(
        (pos(&world, id)[1] - 0.1).abs() < 0.02,
        "fell to the floor: {:?}",
        pos(&world, id)
    );
}

// ----------------------------------------------------------------------
// Done when: `gravity_scale = 0` stops a falling body accelerating from
// the next step
// ----------------------------------------------------------------------

#[test]
fn gravity_scale_zero_mid_fall_stops_the_acceleration_the_next_step() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "ball", &ball(0.0, ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 30);
    let vy = |sys: &PhysicsSystem| body(sys, id).linvel().y;
    let half_second = vy(&sys);
    assert!(
        (half_second + 9.81 * 0.5).abs() < 0.01,
        "falling at g t: {half_second}"
    );

    set(&mut world, id, "rigidbody", "gravity_scale", "0.0");
    let mut speeds = Vec::new();
    for _ in 0..30 {
        steps(&mut sys, &mut world, 1);
        speeds.push(vy(&sys));
    }
    eprintln!("before {half_second}, after {:?}", &speeds[..3]);
    for v in &speeds {
        assert!(
            (v - half_second).abs() < 1e-5,
            "drifts on at the speed it had: {v} against {half_second}"
        );
    }

    // Moon gravity, while it flies: a sixth of g from the next step
    set(&mut world, id, "rigidbody", "gravity_scale", "0.1654");
    let v0 = vy(&sys);
    steps(&mut sys, &mut world, 60);
    let gained = v0 - vy(&sys);
    assert!(
        (gained - 9.81 * 0.1654).abs() < 0.01,
        "a second at moon gravity gains 1.62 m/s: {gained}"
    );
}

#[test]
fn damping_written_mid_flight_slows_a_body_from_the_next_step() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "ball", &ball(0.0, "gravity_scale = 0.0\n"));
    sys.initialize(&mut world).unwrap();
    let handle = sys.sync.body_map[&id];
    sys.physics_world
        .rigid_body_set
        .get_mut(handle)
        .unwrap()
        .set_linvel(vector![4.0, 0.0, 0.0], true);
    steps(&mut sys, &mut world, 10);
    assert!((body(&sys, id).linvel().x - 4.0).abs() < 1e-5, "undamped");

    set(&mut world, id, "rigidbody", "linear_damping", "2.0");
    set(&mut world, id, "rigidbody", "angular_damping", "3.0");
    steps(&mut sys, &mut world, 60);
    let b = body(&sys, id);
    assert_eq!(b.linear_damping(), 2.0);
    assert_eq!(b.angular_damping(), 3.0);
    // Rapier damps v / (1 + c dt) a step: 4 / (1 + 2/60)^60 = 0.56
    let v = b.linvel().x;
    assert!((v - 0.56).abs() < 0.02, "a second at damping 2: {v}");
}

#[test]
fn a_mass_written_later_is_the_bodys_whole_mass() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "crate", &crate_at(0.0, "mass = 2.0\n"));
    let free = spawn(
        &mut world,
        "free",
        "[transform]\nposition = [5, 5, 0]\n[rigidbody]\nbody_type = \"dynamic\"\nmass = 2.0\n",
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 2);
    assert!((body(&sys, id).mass() - 2.0).abs() < 1e-4);

    set(&mut world, id, "rigidbody", "mass", "25.0");
    set(&mut world, free, "rigidbody", "mass", "7.0");
    steps(&mut sys, &mut world, 1);
    assert!(
        (body(&sys, id).mass() - 25.0).abs() < 1e-3,
        "the crate weighs 25 kg: {}",
        body(&sys, id).mass()
    );
    assert!(
        (body(&sys, free).mass() - 7.0).abs() < 1e-3,
        "a body with no collider weighs 7 kg: {}",
        body(&sys, free).mass()
    );
    // In the box's shape still: I = m (1 + 1) / 12 about each axis
    let inertia = body(&sys, id)
        .mass_properties()
        .local_mprops
        .principal_inertia();
    assert!((inertia.x - 25.0 / 6.0).abs() < 1e-2, "{inertia:?}");
}

#[test]
fn a_2d_body_frozen_and_let_go_still_turns_about_z_only() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let id = spawn(&mut world, "crate", &crate_at(0.0, "mode_2d = true\n"));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 5);
    let locked = |sys: &PhysicsSystem| body(sys, id).locked_axes();
    let dynamic_locks = locked(&sys);
    assert!(dynamic_locks.contains(LockedAxes::ROTATION_LOCKED_X));

    set(&mut world, id, "rigidbody", "body_type", "\"kinematic\"");
    steps(&mut sys, &mut world, 5);
    set(&mut world, id, "rigidbody", "body_type", "\"dynamic\"");
    steps(&mut sys, &mut world, 5);
    assert_eq!(locked(&sys), dynamic_locks, "locked as when it was made");
}

// ----------------------------------------------------------------------
// Friction and restitution on the collider
// ----------------------------------------------------------------------

/// A block on a 20 degree slope (friction 0.5; tan 20 = 0.364), with
/// `extra` collider lines, and its id.
fn block_on_slope(world: &mut FlintWorld, extra: &str) -> EntityId {
    spawn(
        world,
        "slope",
        "[transform]\nposition = [0, 0, 0]\nrotation = [0, 0, 20]\n\
         [rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 4]\n",
    );
    let a = 20f32.to_radians();
    let (nx, ny) = (-a.sin(), a.cos());
    spawn(
        world,
        "block",
        &format!(
            "[transform]\nposition = [{x}, {y}, 0]\nrotation = [0, 0, 20]\n\
             [rigidbody]\nbody_type = \"dynamic\"\n\
             [collider]\nshape = \"box\"\nsize = [0.5, 0.5, 0.5]\n{extra}",
            x = nx * 0.76,
            y = ny * 0.76,
        ),
    )
}

fn travel(a: [f32; 3], b: [f32; 3]) -> f32 {
    ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt()
}

#[test]
fn a_block_held_by_friction_slides_once_its_friction_is_written_down() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = block_on_slope(&mut world, "friction = 0.9\n");
    sys.initialize(&mut world).unwrap();
    // Held long enough to fall asleep
    steps(&mut sys, &mut world, 180);
    let held = pos(&world, id);
    steps(&mut sys, &mut world, 60);
    assert!(travel(held, pos(&world, id)) < 0.01, "held at 0.7");

    // Ice: (0 + 0.5) / 2 = 0.25 under tan 20; and woken to notice
    set(&mut world, id, "collider", "friction", "0.0");
    steps(&mut sys, &mut world, 60);
    let slid = travel(held, pos(&world, id));
    eprintln!("slid {slid:.3} m in a second");
    assert!(slid > 0.3, "the block slides: {slid:.3} m");
    let col = sys.sync.collider_map[&id];
    assert_eq!(sys.physics_world.collider_set[col].friction(), 0.0);
}

#[test]
fn restitution_and_its_rule_written_later_are_set() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "ball", &ball(0.0, ""));
    sys.initialize(&mut world).unwrap();
    set(&mut world, id, "collider", "restitution", "0.8");
    set(&mut world, id, "collider", "restitution_combine", "\"max\"");
    set(&mut world, id, "collider", "friction_combine", "\"min\"");
    steps(&mut sys, &mut world, 1);
    let c = &sys.physics_world.collider_set[sys.sync.collider_map[&id]];
    assert_eq!(c.restitution(), 0.8);
    assert_eq!(c.restitution_combine_rule(), CoefficientCombineRule::Max);
    assert_eq!(c.friction_combine_rule(), CoefficientCombineRule::Min);
    assert_eq!(c.friction(), 0.5, "unsaid friction stays the default");
}

// ----------------------------------------------------------------------
// A step where nothing was written reads nothing
// ----------------------------------------------------------------------

#[test]
fn falling_bodies_are_not_looked_at_and_one_write_is_one_change() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let ids: Vec<EntityId> = (0..6)
        .map(|i| spawn(&mut world, &format!("ball{i}"), &ball(i as f32 * 2.0, "")))
        .collect();
    sys.initialize(&mut world).unwrap();
    // A fall and a landing: every pose written back, none read as a change
    steps(&mut sys, &mut world, 200);
    assert_eq!(sys.sync.rereads, ColliderRereads::default());

    set(&mut world, ids[2], "rigidbody", "gravity_scale", "0.5");
    steps(&mut sys, &mut world, 30);
    assert_eq!(
        sys.sync.rereads,
        ColliderRereads {
            looks: 1,
            bodies: 1,
            ..ColliderRereads::default()
        }
    );
    // A write of the value already there is no change to the body
    set(&mut world, ids[3], "rigidbody", "body_type", "\"dynamic\"");
    set(&mut world, ids[4], "collider", "friction", "0.3");
    steps(&mut sys, &mut world, 30);
    assert_eq!(
        sys.sync.rereads,
        ColliderRereads {
            looks: 3,
            bodies: 1,
            surfaces: 1,
            ..ColliderRereads::default()
        }
    );
}

#[test]
fn a_package_s_own_damping_stays_until_the_field_is_written() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "ball", &ball(0.0, "linear_damping = 0.1\n"));
    sys.initialize(&mut world).unwrap();
    let handle = sys.sync.body_map[&id];
    sys.physics_world
        .rigid_body_set
        .get_mut(handle)
        .unwrap()
        .set_linear_damping(5.0);
    // Another field written: the damping the package set stays
    set(&mut world, id, "rigidbody", "gravity_scale", "0.5");
    steps(&mut sys, &mut world, 3);
    assert_eq!(body(&sys, id).linear_damping(), 5.0);
    set(&mut world, id, "rigidbody", "linear_damping", "0.2");
    steps(&mut sys, &mut world, 1);
    assert_eq!(body(&sys, id).linear_damping(), 0.2);
}

// ----------------------------------------------------------------------
// #2347: an entity a script despawns takes its body out of Rapier at the
// next step, with no host told
// ----------------------------------------------------------------------

#[test]
fn a_despawned_crates_body_leaves_the_world_at_the_next_step() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(&mut world, "floor", FLOOR);
    let gone = spawn(&mut world, "crate", &crate_at(0.0, ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 30);
    let bodies = sys.physics_world.rigid_body_set.len();

    world.despawn(gone).unwrap();
    steps(&mut sys, &mut world, 1);
    assert_eq!(sys.physics_world.rigid_body_set.len(), bodies - 1);
    assert!(!sys.sync.body_map.contains_key(&gone));

    // A ball dropped where the crate stood lands on the floor, not on it
    let id = spawn(&mut world, "ball", &ball(0.0, ""));
    steps(&mut sys, &mut world, 240);
    let y = pos(&world, id)[1];
    assert!((y - 0.25).abs() < 0.02, "on the floor: {y}");
}
