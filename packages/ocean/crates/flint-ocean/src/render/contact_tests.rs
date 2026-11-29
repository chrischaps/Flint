//! Contact foam's hulls (#749): read as drawn, several at once, the
//! host's velocity over the differenced one.
use super::pipeline::MAX_CONTACTS;
use super::*;
use flint_core::EntityId;

fn entity(world: &mut FlintWorld, name: &str, transform: &str) -> EntityId {
    let id = world.spawn(name).unwrap();
    world
        .set_component(id, "transform", toml::from_str(transform).unwrap())
        .unwrap();
    id
}

fn hull(world: &mut FlintWorld, name: &str, transform: &str) -> EntityId {
    let id = entity(world, name, transform);
    world
        .set_component(
            id,
            "ocean_contact",
            toml::from_str("half_x = 0.5\nhalf_z = 1.0").unwrap(),
        )
        .unwrap();
    id
}

fn water() -> OceanFeature {
    OceanFeature::new()
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() < 1e-5
}

#[test]
fn a_parented_hull_foams_where_its_parent_puts_it() {
    let mut world = FlintWorld::new();
    let boat = entity(
        &mut world,
        "boat",
        "position = [10.0, 0.0, 4.0]\nrotation = [0.0, 90.0, 0.0]",
    );
    let h = hull(&mut world, "hull", "position = [0.0, 0.0, 2.0]");
    world.set_parent(h, boat).unwrap();
    let mut w = water();
    w.extract_contact(&world, 0.0);
    let c = &w.contacts[0];
    // The boat's yaw of 90 turns the hull's +Z offset onto +X
    assert!(
        close(c.position[0], 12.0) && close(c.position[2], 4.0),
        "{c:?}"
    );
    assert!(
        close(c.heading[0], 0.0) && close(c.heading[1], 1.0),
        "{c:?}"
    );
}

#[test]
fn a_quaternion_posed_hull_keeps_its_yaw() {
    let mut world = FlintWorld::new();
    let s = std::f32::consts::FRAC_1_SQRT_2;
    hull(
        &mut world,
        "dinghy",
        &format!("rotation_quat = [0.0, {s}, 0.0, {s}]"),
    );
    let mut w = water();
    w.extract_contact(&world, 0.0);
    let c = &w.contacts[0];
    assert!(
        close(c.heading[0], 0.0) && close(c.heading[1], 1.0),
        "{c:?}"
    );
}

#[test]
fn an_euler_yaw_reads_as_before() {
    // The old reading was rotation[1]'s cos and sin: an upright hull
    // keeps it (bit for bit at 0, Float's raft at rest)
    for yaw in [0.0f32, 20.0, -35.0, 135.0] {
        let mut world = FlintWorld::new();
        hull(&mut world, "raft", &format!("rotation = [0.0, {yaw}, 0.0]"));
        let mut w = water();
        w.extract_contact(&world, 0.0);
        let c = &w.contacts[0];
        let r = yaw.to_radians();
        assert!(
            close(c.heading[0], r.cos()) && close(c.heading[1], r.sin()),
            "{yaw}: {c:?}"
        );
    }
    let mut world = FlintWorld::new();
    hull(
        &mut world,
        "raft",
        "position = [0.0, 0.05, 0.0]\nrotation = [0.0, 0.0, 0.0]",
    );
    let mut w = water();
    w.extract_contact(&world, 0.0);
    assert_eq!(w.contacts[0].heading, [1.0, 0.0]);
    assert_eq!(w.contacts[0].half, [0.5, 1.0]);
}

#[test]
fn a_pitched_and_rolled_hull_keeps_its_heading() {
    // A raft riding the swell: pitch and roll must not swing the ring
    let mut world = FlintWorld::new();
    hull(&mut world, "raft", "rotation = [8.0, 30.0, -6.0]");
    let mut w = water();
    w.extract_contact(&world, 0.0);
    let yaw = w.contacts[0].heading[1]
        .atan2(w.contacts[0].heading[0])
        .to_degrees();
    assert!((yaw - 30.0).abs() < 1.0, "heading {yaw}");
}

#[test]
fn scale_grows_the_footprint() {
    let mut world = FlintWorld::new();
    let parent = entity(&mut world, "barge", "scale = [2.0, 1.0, 3.0]");
    let h = hull(&mut world, "hull", "position = [0.0, 0.0, 0.0]");
    world.set_parent(h, parent).unwrap();
    let mut w = water();
    w.extract_contact(&world, 0.0);
    assert!(close(w.contacts[0].half[0], 1.0) && close(w.contacts[0].half[1], 3.0));
}

#[test]
fn two_hulls_both_foam() {
    let mut world = FlintWorld::new();
    hull(&mut world, "skiff", "position = [-4.0, 0.0, 0.0]");
    hull(&mut world, "tender", "position = [4.0, 0.0, 0.0]");
    let mut w = water();
    w.extract_contact(&world, 0.0);
    let foaming: Vec<&str> = w
        .contacts_to_foam([0.0, 5.0, 10.0])
        .iter()
        .map(|c| c.name.as_str())
        .collect();
    assert_eq!(foaming, ["skiff", "tender"]);
}

#[test]
fn past_the_limit_the_nearest_foam() {
    let mut world = FlintWorld::new();
    for i in 0..MAX_CONTACTS + 2 {
        hull(
            &mut world,
            &format!("boat_{i}"),
            &format!("position = [{}.0, 0.0, 0.0]", i * 10),
        );
    }
    let mut w = water();
    w.extract_contact(&world, 0.0);
    // The camera stands by the last two
    let camera = [((MAX_CONTACTS + 1) * 10) as f32, 5.0, 0.0];
    let mut foaming: Vec<String> = w
        .contacts_to_foam(camera)
        .iter()
        .map(|c| c.name.clone())
        .collect();
    foaming.sort();
    assert_eq!(foaming, ["boat_2", "boat_3", "boat_4", "boat_5"]);
    // Each left out is warned about once
    assert_eq!(
        *w.contact_warned.borrow(),
        ["boat_0".to_string(), "boat_1".to_string()]
            .into_iter()
            .collect()
    );
    w.contacts_to_foam(camera);
    assert_eq!(w.contact_warned.borrow().len(), 2);
}

#[test]
fn velocity_is_differenced_per_hull() {
    let mut world = FlintWorld::new();
    let a = hull(&mut world, "a", "position = [0.0, 0.0, 0.0]");
    hull(&mut world, "b", "position = [9.0, 0.0, 0.0]");
    let mut w = water();
    w.extract_contact(&world, 0.0);
    // a moves 1 m along X in 0.5 s; b stays
    world
        .set_component(
            a,
            "transform",
            toml::from_str("position = [1.0, 0.0, 0.0]").unwrap(),
        )
        .unwrap();
    w.extract_contact(&world, 0.5);
    // k = min(10 * 0.5, 1) = 1: the speed in full
    assert!(close(w.contacts[0].velocity[0], 2.0), "{:?}", w.contacts[0]);
    assert_eq!(w.contacts[1].velocity, [0.0; 3]);
}

#[test]
fn the_hosts_velocity_wins() {
    let mut world = FlintWorld::new();
    let a = hull(&mut world, "a", "position = [0.0, 0.0, 0.0]");
    let mut w = water();
    w.set_contact_velocities(&[(a, [0.0, -1.5, 0.75])]);
    w.extract_contact(&world, 0.0);
    assert_eq!(w.contacts[0].velocity, [0.0, -1.5, 0.75]);
    // Clamped as a differenced one is
    w.set_contact_velocities(&[(a, [40.0, 0.0, 0.0])]);
    w.extract_contact(&world, 0.1);
    assert_eq!(w.contacts[0].velocity[0], CONTACT_MAX_SPEED);
}

#[test]
fn no_hull_no_foam() {
    let world = FlintWorld::new();
    let mut w = water();
    w.extract_contact(&world, 0.0);
    assert!(w.contacts_to_foam([0.0; 3]).is_empty());
}
