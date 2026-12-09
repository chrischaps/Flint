//! The physics view and its counts (#1770): the Physics panel's numbers
//! against a world whose bodies are known, and each shape's lines where
//! Rapier has the collider.

use super::debug_view::*;
use super::*;
use flint_core::world_line::WorldLine;

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    let table: toml::Table = toml::from_str(text).unwrap();
    for (component, data) in table {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

/// A floor, a trigger on it, a kinematic lift, three balls resting on the
/// floor, and a pendulum hung from a static anchor: three static bodies,
/// one kinematic, four dynamic, eight colliders (one a sensor), a joint.
fn test_world() -> (FlintWorld, PhysicsSystem) {
    let mut world = FlintWorld::new();
    spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0, -0.5, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 20]\n",
    );
    spawn(
        &mut world,
        "trigger",
        "[transform]\nposition = [6, 1, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [1, 2, 1]\nis_sensor = true\n",
    );
    spawn(
        &mut world,
        "lift",
        "[transform]\nposition = [-6, 2, 0]\n[rigidbody]\nbody_type = \"kinematic\"\n\
         [collider]\nshape = \"box\"\nsize = [2, 0.2, 2]\n",
    );
    for (i, x) in [-2.0f32, 0.0, 2.0].into_iter().enumerate() {
        spawn(
            &mut world,
            &format!("ball_{i}"),
            &format!(
                "[transform]\nposition = [{x}, 0.25, 3]\n[rigidbody]\nbody_type = \"dynamic\"\n\
                 [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n"
            ),
        );
    }
    let anchor = spawn(
        &mut world,
        "anchor",
        "[transform]\nposition = [0, 5, -4]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [0.2, 0.2, 0.2]\n",
    );
    let bob = spawn(
        &mut world,
        "bob",
        "[transform]\nposition = [2, 0, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\
         [joint]\ntype = \"hinge\"\nanchor = [-2, 0, 0]\naxis = [0, 0, 1]\n",
    );
    world.set_parent(bob, anchor).unwrap();
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    (world, sys)
}

#[test]
fn the_panels_counts_are_the_test_worlds() {
    let (mut world, mut sys) = test_world();
    let at_rest = sys.stats();
    assert_eq!(
        (
            at_rest.static_bodies,
            at_rest.kinematic_bodies,
            at_rest.dynamic_bodies
        ),
        (3, 1, 4),
        "{at_rest:?}"
    );
    assert_eq!(
        (at_rest.colliders, at_rest.sensors, at_rest.joints),
        (8, 1, 1)
    );
    assert_eq!(
        (at_rest.awake, at_rest.asleep),
        (4, 0),
        "nothing sleeps at its start"
    );
    assert_eq!(at_rest.step_ms, None, "no step yet");
    assert_eq!(at_rest.gravity, [0.0, -9.81, 0.0]);

    // A few steps in: each ball touches the floor, and nothing else does
    // (the bob swings clear, the trigger's overlap is no contact)
    for _ in 0..10 {
        sys.step(&mut world, 1.0 / 60.0);
    }
    let touching = sys.stats();
    assert_eq!(touching.contact_pairs, 3, "{touching:?}");
    assert!(touching.contact_points >= 3, "{touching:?}");
    assert_eq!(touching.steps, 10);
    assert!(touching.step_ms.is_some_and(|ms| ms >= 0.0));

    // Four seconds on, the balls at rest have gone to sleep; the pendulum
    // still swings
    for _ in 0..240 {
        sys.step(&mut world, 1.0 / 60.0);
    }
    let later = sys.stats();
    assert_eq!((later.awake, later.asleep), (1, 3), "{later:?}");
    assert_eq!(later.dynamic_bodies, later.awake + later.asleep);
}

/// The end points of `lines`, each to a millimetre.
fn ends(lines: &[WorldLine]) -> std::collections::BTreeSet<[i32; 3]> {
    let mm = |p: [f32; 3]| p.map(|v| (v * 1000.0).round() as i32);
    lines.iter().flat_map(|l| [mm(l.a), mm(l.b)]).collect()
}

#[test]
fn a_box_is_its_twelve_edges_where_the_collider_is() {
    let mut world = FlintWorld::new();
    spawn(
        &mut world,
        "crate",
        "[transform]\nposition = [1, 2, 3]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [2, 4, 6]\n",
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mut out = Vec::new();
    let drawn = sys.debug_lines(ViewParts::default(), &mut out);
    assert_eq!(drawn.colliders, 1);
    assert_eq!(out.len(), 12, "a box's edges");
    assert_eq!(drawn.segments, 12);
    let mut corners = std::collections::BTreeSet::new();
    for x in [0, 2000] {
        for y in [0, 4000] {
            for z in [0, 6000] {
                corners.insert([x, y, z]);
            }
        }
    }
    assert_eq!(
        ends(&out),
        corners,
        "the corners of a 2x4x6 box about (1, 2, 3)"
    );
    assert!(out.iter().all(|l| l.color == STATIC));
}

#[test]
fn each_body_is_drawn_in_its_types_colour_and_a_sensor_dashed() {
    let (mut world, mut sys) = test_world();
    for _ in 0..250 {
        sys.step(&mut world, 1.0 / 60.0);
    }
    let mut out = Vec::new();
    let drawn = sys.debug_lines(
        ViewParts {
            colliders: true,
            joints: false,
            contacts: false,
        },
        &mut out,
    );
    assert_eq!(drawn.colliders, 8);
    let count = |c: [f32; 4]| out.iter().filter(|l| l.color == c).count();
    // Each ball is three rings, the bob awake, three balls asleep
    let ball = 3 * 24;
    assert_eq!(count(DYNAMIC), ball, "the swinging bob");
    assert_eq!(count(SLEEPING), 3 * ball, "the three balls at rest");
    assert_eq!(count(KINEMATIC), 12, "the lift");
    // Static: the floor's and the anchor's twelve edges, and the trigger's
    // dashes, none longer than a dash
    let solid = out
        .iter()
        .filter(|l| l.color == STATIC)
        .filter(|l| {
            let d: f32 = (0..3).map(|i| (l.b[i] - l.a[i]).powi(2)).sum();
            d.sqrt() > 0.121
        })
        .count();
    assert_eq!(solid, 24, "floor and anchor edges are whole");
    assert!(
        count(STATIC) > 24 + 12,
        "the trigger's twelve edges are dashed"
    );
}

#[test]
fn a_joint_draws_its_anchors_and_hinge_axis_and_contacts_their_points() {
    let (mut world, mut sys) = test_world();
    for _ in 0..10 {
        sys.step(&mut world, 1.0 / 60.0);
    }
    let mut out = Vec::new();
    let drawn = sys.debug_lines(
        ViewParts {
            colliders: false,
            joints: true,
            contacts: false,
        },
        &mut out,
    );
    assert_eq!(drawn.joints, 1);
    // Two centre-to-anchor lines, two crosses of three, the hinge's axis
    // (and the gap's line only if the anchors drift)
    let joint = out.iter().filter(|l| l.color == JOINT).count();
    assert_eq!(joint, 2 + 6 + 1, "{out:?}");
    // The axis is along world Z through the anchor at (0, 5, -4)
    let axis = out
        .iter()
        .find(|l| (l.a[2] - l.b[2]).abs() > 0.5)
        .expect("the hinge axis");
    assert!((axis.a[0]).abs() < 1e-3 && (axis.a[1] - 5.0).abs() < 1e-3);

    let mut out = Vec::new();
    let drawn = sys.debug_lines(
        ViewParts {
            colliders: false,
            joints: false,
            contacts: true,
        },
        &mut out,
    );
    assert_eq!(drawn.contacts, sys.stats().contact_points);
    assert_eq!(
        out.len(),
        drawn.contacts * 4,
        "a cross of three and a normal each"
    );
    assert!(out.iter().all(|l| l.color == CONTACT));
    // Each ball's contact is on the floor's top, under it
    assert!(out.iter().all(|l| l.a[1].abs() < 0.05), "{out:?}");
}

#[test]
fn every_shape_a_collider_can_be_draws_inside_its_bounds() {
    let mut world = FlintWorld::new();
    for (i, shape) in ["box", "sphere", "capsule", "cylinder"]
        .into_iter()
        .enumerate()
    {
        spawn(
            &mut world,
            &format!("s{i}"),
            &format!(
                "[transform]\nposition = [{x}, 1, 0]\n[rigidbody]\nbody_type = \"static\"\n\
                 [collider]\nshape = \"{shape}\"\nsize = [1, 2, 1]\n",
                x = i as f32 * 3.0
            ),
        );
    }
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mut out = Vec::new();
    let drawn = sys.debug_lines(ViewParts::default(), &mut out);
    assert_eq!(drawn.colliders, 4);
    for line in &out {
        for p in [line.a, line.b] {
            // Each shape is 1 x 2 x 1 about (3i, 1, 0)
            let i = (p[0] / 3.0).round();
            assert!((p[0] - i * 3.0).abs() <= 0.5 + 1e-3, "{p:?}");
            assert!((p[1] - 1.0).abs() <= 1.0 + 1e-3, "{p:?}");
            assert!(p[2].abs() <= 0.5 + 1e-3, "{p:?}");
        }
    }
}
