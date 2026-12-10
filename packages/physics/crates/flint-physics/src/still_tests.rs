//! A forest standing still costs a step almost nothing (#1839): 5,000
//! static trunks on a terrain, a few balls among them, each part of the
//! step timed.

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

/// The ground's height at (x, z): a gentle swell, so trunks stand at many
/// heights as on the Mountain.
fn ground(x: f32, z: f32) -> f32 {
    (x * 0.05).sin() * 2.0 + (z * 0.04).cos() * 1.5 + z * 0.1
}

/// Metres a side of the forest's ground.
const SIDE: f32 = 220.0;

/// A terrain's heightfield `SIDE` a side, and `trunks` static capsules
/// standing on it as scatter makes them: the terrain's children, turned
/// and scaled, a static body and a capsule offset up by half its height.
/// `balls` dynamic balls dropped among them.
fn forest(trunks: usize, balls: usize) -> (FlintWorld, PhysicsSystem, Vec<EntityId>) {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let terrain = spawn(&mut world, "terrain", "[transform]\nposition = [0, 0, 0]\n");
    let n = 129;
    let cell = SIDE / (n - 1) as f32;
    let heights = (0..n * n)
        .map(|i| ground((i % n) as f32 * cell, (i / n) as f32 * cell))
        .collect();
    let field = StaticHeightfield {
        columns: n,
        rows: n,
        heights,
        width: SIDE,
        depth: SIDE,
        origin: [0.0, 0.0, 0.0],
    };
    sys.register_static_heightfield(terrain, &field, 0.8, 0.0);

    let per_row = (trunks as f32).sqrt().ceil() as usize;
    let spacing = SIDE / (per_row + 1) as f32;
    for i in 0..trunks {
        let (x, z) = (
            ((i % per_row) + 1) as f32 * spacing,
            ((i / per_row) + 1) as f32 * spacing,
        );
        let s = 0.8 + (i * 7 % 5) as f32 * 0.1;
        let id = spawn(
            &mut world,
            &format!("terrain__pine_{i}"),
            &format!(
                "[transform]\nposition = [{x}, {y}, {z}]\nrotation = [0, {yaw}, 0]\n\
                 scale = [{s}, {s}, {s}]\n\
                 [rigidbody]\nbody_type = \"static\"\n\
                 [collider]\nshape = \"capsule\"\nsize = [0.6, 6, 0.6]\noffset = [0, 3, 0]\n",
                y = ground(x, z),
                yaw = (i * 37 % 360) as f32,
            ),
        );
        world.set_parent(id, terrain).unwrap();
    }
    let movers = (0..balls)
        .map(|i| {
            let (x, z) = (20.0 + i as f32 * 7.3, 30.0 + i as f32 * 5.1);
            spawn(
                &mut world,
                &format!("ball{i}"),
                &format!(
                    "[transform]\nposition = [{x}, {y}, {z}]\n\
                     [rigidbody]\nbody_type = \"dynamic\"\n\
                     [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
                    y = ground(x, z) + 3.0,
                ),
            )
        })
        .collect();
    sys.initialize(&mut world).unwrap();
    (world, sys, movers)
}

fn steps(sys: &mut PhysicsSystem, world: &mut FlintWorld, n: usize) {
    let mut bus = EventBus::new();
    for _ in 0..n {
        sys.fixed_update(world, 1.0 / 60.0, &mut bus).unwrap();
    }
}

fn pose(sys: &PhysicsSystem, id: EntityId) -> Isometry<f32> {
    *sys.physics_world.rigid_body_set[sys.body_of(id).unwrap()].position()
}

fn set(world: &mut FlintWorld, id: EntityId, component: &str, field: &str, value: &str) {
    let value: toml::Value =
        toml::from_str::<toml::Table>(&format!("v = {value}")).unwrap()["v"].clone();
    world.set_field(id, component, field, value).unwrap();
}

// ----------------------------------------------------------------------
// Rapier sees no pair of two fixed colliders, and a trunk let go still
// stands on the ground
// ----------------------------------------------------------------------

#[test]
fn the_forest_and_its_ground_stand_outside_rapiers_broad_phase() {
    let (mut world, mut sys, _) = forest(400, 0);
    steps(&mut sys, &mut world, 2);
    let pw = &sys.physics_world;
    assert_eq!(pw.narrow_phase.contact_pairs().count(), 0);
    // Every trunk and the ground are fixed: none is in the multi-SAP, and
    // two fixed colliders are never paired, so nothing is held either
    // (#1962; before, each trunk's pair with the ground was held)
    assert_eq!(pw.broad_phase.outside(), 401);
    assert_eq!(pw.broad_phase.held(), 0);
}

#[test]
fn a_ball_among_the_trunks_meets_the_ground_and_a_trunk_outside() {
    let (mut world, mut sys, balls) = forest(400, 1);
    // A trunk in the ball's way, rolled into: x 20, z 30, as `forest` drops
    // ball0
    let trunk = world.get_id("terrain__pine_0").unwrap();
    set(
        &mut world,
        trunk,
        "transform",
        "position",
        &format!("[21, {}, 30]", ground(21.0, 30.0)),
    );
    sys.remove_entity(trunk);
    steps(&mut sys, &mut world, 1);
    let pw = &sys.physics_world;
    // The ground and the moved trunk stand outside, the ball inside
    assert_eq!(pw.broad_phase.outside(), 401);
    let ball = sys.body_of(balls[0]).unwrap();
    let kick = pw.rigid_body_set[ball].colliders()[0];
    let set_v = |sys: &mut PhysicsSystem| {
        let body = &mut sys.physics_world.rigid_body_set[ball];
        body.set_linvel(vector![4.0, 0.0, 0.0], true);
    };
    steps(&mut sys, &mut world, 40);
    set_v(&mut sys);
    let mut touched = Vec::new();
    for _ in 0..60 {
        steps(&mut sys, &mut world, 1);
        let pw = &sys.physics_world;
        for pair in pw.narrow_phase.contact_pairs_with(kick) {
            if pair.has_any_active_contact {
                let other = if pair.collider1 == kick {
                    pair.collider2
                } else {
                    pair.collider1
                };
                touched.push(sys.entity_of_collider(other));
            }
        }
    }
    let ground = world.get_id("terrain");
    let trunk = world.get_id("terrain__pine_0");
    assert!(touched.contains(&ground), "{touched:?}");
    assert!(touched.contains(&trunk), "{touched:?}");
    // It was stopped by the trunk, never passing through it
    let x = pose(&sys, balls[0]).translation.x;
    assert!(x < 21.0, "x {x}");
}

#[test]
fn a_trunk_made_dynamic_stands_on_the_ground_it_was_held_from() {
    let (mut world, mut sys, _) = forest(100, 0);
    steps(&mut sys, &mut world, 2);
    let trunk = world.get_id("terrain__pine_44").unwrap();
    let before = pose(&sys, trunk).translation.vector;
    set(&mut world, trunk, "rigidbody", "body_type", "\"dynamic\"");
    steps(&mut sys, &mut world, 120);
    let after = pose(&sys, trunk).translation.vector;
    // Its capsule's foot was on the ground: it settles a few centimetres,
    // never falls through
    assert!(
        (after.y - before.y).abs() < 0.5,
        "before {before:?}, after {after:?}"
    );
    assert!(sys.physics_world.narrow_phase.contact_pairs().count() > 0);
}

#[test]
fn a_ball_rolled_away_from_a_trunk_made_kinematic_leaves_no_pair() {
    let (mut world, mut sys, balls) = forest(100, 1);
    let trunk = world.get_id("terrain__pine_0").unwrap();
    set(
        &mut world,
        trunk,
        "transform",
        "position",
        &format!("[21, {}, 30]", ground(21.0, 30.0)),
    );
    sys.remove_entity(trunk);
    steps(&mut sys, &mut world, 40);
    let ball = sys.body_of(balls[0]).unwrap();
    let push = |sys: &mut PhysicsSystem, x: f32| {
        sys.physics_world.rigid_body_set[ball].set_linvel(vector![x, 0.0, 0.0], true);
    };
    let collider = |sys: &PhysicsSystem, body: RigidBodyHandle| {
        sys.physics_world.rigid_body_set[body].colliders()[0]
    };
    let pair = |sys: &PhysicsSystem| {
        let (a, b) = (
            collider(sys, ball),
            collider(sys, sys.body_of(trunk).unwrap()),
        );
        sys.physics_world
            .narrow_phase
            .contact_pair(a, b)
            .map(|p| p.has_any_active_contact)
    };
    // Pressed against the trunk
    for _ in 0..30 {
        push(&mut sys, 3.0);
        steps(&mut sys, &mut world, 1);
    }
    assert_eq!(pair(&sys), Some(true));
    // The trunk made kinematic through Rapier, as a package's `rapier_mut`
    // could, and never moved: it goes inside the multi-SAP, which follows
    // its pair with the ball from there
    let body = sys.body_of(trunk).unwrap();
    sys.physics_world.rigid_body_set[body]
        .set_body_type(RigidBodyType::KinematicPositionBased, true);
    steps(&mut sys, &mut world, 1);
    assert_eq!(sys.physics_world.broad_phase.outside(), 100);
    for _ in 0..40 {
        push(&mut sys, -6.0);
        steps(&mut sys, &mut world, 1);
    }
    // Rolled metres off: the inner phase followed the pair and dropped it
    assert!(pose(&sys, balls[0]).translation.x < 17.0);
    assert_eq!(pair(&sys), None);
}

#[test]
fn balls_among_the_trunks_roll_to_the_bit_as_with_rapiers_own_broad_phase() {
    let run = |plain: bool| {
        let (mut world, mut sys, balls) = forest(900, 6);
        sys.physics_world.broad_phase.plain = plain;
        let trunk = world.get_id("terrain__pine_120").unwrap();
        let mut path = Vec::new();
        for step in 0..240 {
            if step == 60 {
                // A trunk let go mid-run, and one taken away
                set(&mut world, trunk, "rigidbody", "body_type", "\"dynamic\"");
                let gone = world.get_id("terrain__pine_300").unwrap();
                sys.remove_entity(gone);
                world.despawn(gone).unwrap();
            }
            steps(&mut sys, &mut world, 1);
            path.extend(balls.iter().chain([&trunk]).map(|&b| pose(&sys, b)));
        }
        path
    };
    let (ours, rapiers) = (run(false), run(true));
    assert_eq!(ours.len(), rapiers.len());
    for (i, (a, b)) in ours.iter().zip(&rapiers).enumerate() {
        assert_eq!(a, b, "pose {i} differs");
    }
}

// ----------------------------------------------------------------------
// The passes visit what was written, and every change is still heard
// ----------------------------------------------------------------------

#[test]
fn a_still_step_looks_at_no_trunk() {
    let (mut world, mut sys, _) = forest(400, 0);
    steps(&mut sys, &mut world, 3);
    let before = sys.sync.rereads;
    steps(&mut sys, &mut world, 10);
    assert_eq!(sys.sync.rereads, before);
}

#[test]
fn a_change_is_heard_after_more_writes_than_the_log_holds() {
    let (mut world, mut sys, _) = forest(100, 0);
    steps(&mut sys, &mut world, 2);
    let trunk = world.get_id("terrain__pine_7").unwrap();
    let busy = world.spawn("busy").unwrap();
    for i in 0..flint_ecs::WRITE_LOG + 10 {
        world
            .set_field(busy, "counter", "n", toml::Value::Integer(i as i64))
            .unwrap();
    }
    set(&mut world, trunk, "collider", "is_sensor", "true");
    set(&mut world, trunk, "rigidbody", "linear_damping", "0.5");
    let rb = sys.physics_world.rigid_body_set[sys.body_of(trunk).unwrap()].linear_damping();
    assert_eq!(rb, 0.0);
    steps(&mut sys, &mut world, 1);
    let pw = &sys.physics_world;
    let body = &pw.rigid_body_set[sys.body_of(trunk).unwrap()];
    assert_eq!(body.linear_damping(), 0.5);
    assert!(pw.collider_set[body.colliders()[0]].is_sensor());
}

#[test]
fn a_ground_scaled_later_rescales_every_trunk_under_it() {
    let (mut world, mut sys, _) = forest(50, 0);
    steps(&mut sys, &mut world, 2);
    let terrain = world.get_id("terrain").unwrap();
    let before = sys.sync.rereads.shapes;
    set(&mut world, terrain, "transform", "scale", "[2, 2, 2]");
    steps(&mut sys, &mut world, 1);
    assert_eq!(sys.sync.rereads.shapes - before, 50);
}

#[test]
fn a_body_taken_out_whose_entity_stays_is_made_again() {
    let (mut world, mut sys, _) = forest(10, 0);
    steps(&mut sys, &mut world, 2);
    let trunk = world.get_id("terrain__pine_3").unwrap();
    sys.remove_entity(trunk);
    assert!(sys.body_of(trunk).is_none());
    steps(&mut sys, &mut world, 1);
    assert!(sys.body_of(trunk).is_some());
}

#[test]
fn a_rigidbody_added_to_an_old_entity_gets_its_body() {
    let (mut world, mut sys, _) = forest(10, 0);
    steps(&mut sys, &mut world, 2);
    let late = world.spawn("late").unwrap();
    steps(&mut sys, &mut world, 5);
    world
        .set_component(
            late,
            "transform",
            toml::from_str::<toml::Value>("position = [50, 20, 50]").unwrap(),
        )
        .unwrap();
    steps(&mut sys, &mut world, 5);
    for (component, text) in [
        ("rigidbody", "body_type = \"dynamic\""),
        ("collider", "shape = \"sphere\"\nsize = [1, 1, 1]"),
    ] {
        world
            .set_component(
                late,
                component,
                toml::from_str::<toml::Value>(text).unwrap(),
            )
            .unwrap();
    }
    steps(&mut sys, &mut world, 30);
    assert!(world.get_transform(late).unwrap().position.y < 19.0);
}

/// Each part of a fixed step, in the order `sync_in` and
/// `step_and_publish` run them.
const PARTS: [&str; 9] = [
    "sync_to_rapier",
    "sync_joints",
    "update_bodies",
    "update_kinematic_bodies",
    "update_colliders",
    "update_joint_targets",
    "rapier step",
    "events",
    "sync_out",
];

/// One fixed step, as `fixed_update` takes it, each part timed (seconds).
fn timed_step(sys: &mut PhysicsSystem, world: &mut FlintWorld) -> [f64; 9] {
    let mut t = [0.0; 9];
    let mut clock = std::time::Instant::now();
    let mut lap = |t: &mut [f64; 9], i: usize| {
        let now = std::time::Instant::now();
        t[i] = (now - clock).as_secs_f64();
        clock = now;
    };
    let (sync, physics) = (&mut sys.sync, &mut sys.physics_world);
    sync.sync_to_rapier(world, physics);
    lap(&mut t, 0);
    sync.sync_joints(world, physics);
    lap(&mut t, 1);
    sync.update_bodies(world, physics);
    lap(&mut t, 2);
    sync.update_kinematic_bodies(world, physics, 0, 1.0);
    lap(&mut t, 3);
    sync.update_colliders(world, physics);
    lap(&mut t, 4);
    sync.update_joint_targets(world, physics);
    lap(&mut t, 5);
    physics.step(1.0 / 60.0);
    lap(&mut t, 6);
    // As `step_and_publish` reads them: each event's entity
    for event in physics.drain_collision_events() {
        let _ = sync.entity_of(event.collider1());
    }
    lap(&mut t, 7);
    sync.project_kinematic_joints(physics, 1.0 / 60.0);
    sync.sync_from_rapier(world, physics);
    lap(&mut t, 8);
    t
}

fn median(mut v: Vec<f64>) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

/// What each part of a step costs with 5,000 still trunks: with a few
/// balls rolling among them, then with nothing awake. `cargo test -p
/// flint-physics --release still_forest_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn still_forest_cost() {
    for (label, balls, settle) in [("4 balls rolling", 4, 30), ("nothing awake", 0, 30)] {
        let (mut world, mut sys, _) = forest(5000, balls);
        steps(&mut sys, &mut world, settle);
        let count = 300;
        let mut parts: Vec<Vec<f64>> = vec![Vec::new(); PARTS.len()];
        let mut whole = Vec::new();
        for _ in 0..count {
            let t = timed_step(&mut sys, &mut world);
            whole.push(t.iter().sum::<f64>());
            for (i, v) in t.into_iter().enumerate() {
                parts[i].push(v);
            }
        }
        let awake = sys
            .physics_world
            .island_manager
            .active_dynamic_bodies()
            .len();
        eprintln!(
            "still_forest_cost, 5000 trunks, {label} ({awake} awake): step median {:.1} us",
            median(whole) * 1e6
        );
        for (name, v) in PARTS.iter().zip(parts) {
            eprintln!("  {name:<24} {:>8.1} us", median(v) * 1e6);
        }
    }
}

/// What the step costs after `per_step` trunks arrive in a still forest
/// of 5,000, as a streamed tile's trees do (#1949), each part timed,
/// against the same forest's steps with nothing arriving. `cargo test -p
/// flint-physics --release arriving_trunks_cost -- --ignored --nocapture`
#[test]
#[ignore]
fn arriving_trunks_cost() {
    for per_step in [64usize, 16] {
        let (mut world, mut sys, _) = forest(5000, 0);
        let terrain = world.get_id("terrain").unwrap();
        steps(&mut sys, &mut world, 30);
        let mut parts: Vec<Vec<f64>> = vec![Vec::new(); PARTS.len()];
        let mut whole = Vec::new();
        let mut still = Vec::new();
        let mut n = 0usize;
        for _ in 0..40 {
            for _ in 0..per_step {
                let (x, z) = (
                    3.0 + (n * 7919 % 2140) as f32 * 0.1,
                    3.0 + (n * 104_729 % 2140) as f32 * 0.1,
                );
                let id = spawn(
                    &mut world,
                    &format!("terrain__late_{n}"),
                    &format!(
                        "[transform]\nposition = [{x}, {y}, {z}]\n\
                         [rigidbody]\nbody_type = \"static\"\n\
                         [collider]\nshape = \"capsule\"\nsize = [0.6, 6, 0.6]\noffset = [0, 3, 0]\n",
                        y = ground(x, z),
                    ),
                );
                world.set_parent(id, terrain).unwrap();
                n += 1;
            }
            let t = timed_step(&mut sys, &mut world);
            whole.push(t.iter().sum::<f64>());
            for (i, v) in t.into_iter().enumerate() {
                parts[i].push(v);
            }
            for _ in 0..3 {
                let t = timed_step(&mut sys, &mut world);
                still.push(t.iter().sum::<f64>());
            }
        }
        eprintln!(
            "arriving_trunks_cost, 5000 trunks, {per_step} arriving: step median {:.1} us, max {:.1}; still steps {:.1} us",
            median(whole.clone()) * 1e6,
            whole.iter().cloned().fold(0.0, f64::max) * 1e6,
            median(still) * 1e6
        );
        for (name, v) in PARTS.iter().zip(parts) {
            eprintln!("  {name:<24} {:>8.1} us", median(v) * 1e6);
        }
    }
}
