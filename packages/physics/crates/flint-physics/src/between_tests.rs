//! Dynamic bodies drawn between fixed steps (#1683): a falling ball and a
//! child of it drawn a share of the way through the last step, the world
//! left at the stepped pose, a teleport drawn where it lands, and a body at
//! rest given no offset.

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

/// A ball dropped from 10 m with a child 1 m to its side, and a fixed box.
fn drop() -> (FlintWorld, PhysicsSystem, EntityId, EntityId, EntityId) {
    let mut world = FlintWorld::new();
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0.0, 10.0, 0.0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nradius = 0.2\n",
    );
    let wheel = spawn(
        &mut world,
        "wheel",
        "[transform]\nposition = [1.0, 0.0, 0.0]\n",
    );
    world.set_parent(wheel, ball).unwrap();
    let post = spawn(
        &mut world,
        "post",
        "[transform]\nposition = [5.0, 0.0, 0.0]\n\
         [rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n",
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    (world, sys, ball, wheel, post)
}

fn y(world: &FlintWorld, id: EntityId) -> f32 {
    world.get_world_position(id).unwrap().y
}

#[test]
fn a_falling_body_and_its_child_are_drawn_between_the_last_two_steps() {
    let (mut world, mut sys, ball, wheel, post) = drop();
    let mut events = EventBus::new();
    for _ in 0..30 {
        sys.fixed_update(&mut world, DT, &mut events).unwrap();
    }
    let before = y(&world, ball);
    sys.fixed_update(&mut world, DT, &mut events).unwrap();
    let after = y(&world, ball);
    assert!(after < before - 0.05, "it falls: {before} to {after}");

    for alpha in [0.0, 0.25, 0.5, 0.9] {
        sys.draw_between_steps(&mut world, alpha);
        assert_eq!(sys.drawn_alpha(), alpha);
        let want = before + (after - before) * alpha as f32;
        let drawn = world.drawn_position(ball).unwrap();
        assert!(
            (drawn.y - want).abs() < 1e-4,
            "at {alpha}: drawn at {} where {want} is the blend",
            drawn.y
        );
        assert!(drawn.x.abs() < 1e-5 && drawn.z.abs() < 1e-5);
        // Its child rides with it
        let w = world.drawn_position(wheel).unwrap();
        assert!((w.y - want).abs() < 1e-4 && (w.x - 1.0).abs() < 1e-4);
        // What scripts and physics read is the stepped pose
        assert_eq!(y(&world, ball), after);
        // A fixed body is drawn where it is
        assert_eq!(world.drawn_matrix(post), world.get_world_matrix(post));
    }
    // A whole step on: where the step left it, with no offset at all
    sys.draw_between_steps(&mut world, 1.0);
    assert!(!world.has_drawn_offsets());
    assert_eq!(world.drawn_position(ball).unwrap().y, after);
}

#[test]
fn a_body_moved_by_hand_before_a_step_is_drawn_where_it_was_put() {
    let (mut world, mut sys, ball, _, _) = drop();
    let mut events = EventBus::new();
    for _ in 0..10 {
        sys.fixed_update(&mut world, DT, &mut events).unwrap();
    }
    // A respawn 50 m away, made before the step as `vehicle_place` makes one
    let handle = sys.body_of(ball).unwrap();
    let body = &mut sys.bodies_mut()[handle];
    let mut at = *body.position();
    at.translation.vector.x += 50.0;
    body.set_position(at, true);
    sys.fixed_update(&mut world, DT, &mut events).unwrap();
    sys.draw_between_steps(&mut world, 0.5);
    let drawn = world.drawn_position(ball).unwrap();
    // Half a step's fall from where it was put, not halfway along the 50 m
    assert!(
        (drawn.x - 50.0).abs() < 1e-3,
        "drawn at x {} after a move to 50",
        drawn.x
    );
    let stepped = world.get_world_position(ball).unwrap();
    assert!(drawn.y > stepped.y && drawn.y - stepped.y < 0.1);
}

#[test]
fn a_spinning_body_a_script_moves_is_drawn_where_it_was_put_before_the_next_step() {
    let (mut world, mut sys, ball, wheel, _) = drop();
    let mut events = EventBus::new();
    let handle = sys.body_of(ball).unwrap();
    sys.bodies_mut()[handle].set_angvel(vector![0.0, 10.0, 0.0], true);
    for _ in 0..10 {
        sys.fixed_update(&mut world, DT, &mut events).unwrap();
    }
    sys.draw_between_steps(&mut world, 0.5);
    assert!(world.has_drawn_offsets(), "it falls and turns");

    // A script's `set_position` (#1650), and a frame with no step after it:
    // the turn's offset about the old place would swing it metres off
    let put = toml::from_str::<toml::Table>("v = [50.0, 20.0, 0.0]").unwrap()["v"].clone();
    world.set_field(ball, "transform", "position", put).unwrap();
    sys.draw_between_steps(&mut world, 0.5);
    assert_eq!(
        world.drawn_matrix(ball),
        world.get_world_matrix(ball),
        "drawn where it was put"
    );
    assert_eq!(world.drawn_matrix(wheel), world.get_world_matrix(wheel));

    // The step takes it there, and it is drawn between steps again: that
    // step's own fall and turn, from where it was put
    sys.fixed_update(&mut world, DT, &mut events).unwrap();
    sys.draw_between_steps(&mut world, 0.5);
    assert!(world.has_drawn_offsets());
    let drawn = world.drawn_position(ball).unwrap();
    let stepped = world.get_world_position(ball).unwrap();
    assert!((drawn.x - 50.0).abs() < 1e-3, "drawn at x {}", drawn.x);
    assert!(stepped.y < drawn.y && drawn.y < 20.0);
}

#[test]
fn a_body_at_rest_and_a_cleared_system_have_no_offset() {
    let mut world = FlintWorld::new();
    let crate_id = spawn(
        &mut world,
        "crate",
        "[transform]\nposition = [0.0, 0.0, 0.0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\ngravity_scale = 0.0\n\
         [collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n",
    );
    let mut sys = PhysicsSystem::new();
    sys.initialize(&mut world).unwrap();
    let mut events = EventBus::new();
    sys.fixed_update(&mut world, DT, &mut events).unwrap();
    sys.draw_between_steps(&mut world, 0.5);
    assert!(
        !world.has_drawn_offsets(),
        "nothing moved, nothing is offset"
    );
    assert_eq!(
        world.drawn_matrix(crate_id),
        world.get_world_matrix(crate_id)
    );
    sys.clear();
    assert_eq!(sys.drawn_alpha(), 1.0);
}
