//! Shape queries (#2348): a sphere swept past a thin plate it grazes, what
//! a blast's sphere and a spawn's box overlap, sensors only when asked,
//! and entities left out by name.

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

/// A static box of `size` at `at`, a sensor or not.
fn block(
    world: &mut FlintWorld,
    name: &str,
    at: [f32; 3],
    size: [f32; 3],
    sensor: bool,
) -> EntityId {
    let text = format!(
        "[transform]\nposition = {at:?}\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = {size:?}\nis_sensor = {sensor}\n"
    );
    spawn(world, name, &text)
}

/// The world made and stepped once, so the queries see it.
fn stepped(world: &mut FlintWorld) -> PhysicsSystem {
    let mut physics = PhysicsSystem::new();
    physics.initialize(world).unwrap();
    physics
        .fixed_update(world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
    physics
}

/// A plate 5 cm thick whose lower edge is 0.3 m over the line a bolt
/// flies along: the ray along the bolt's centre passes under it, a sphere
/// of 0.5 m meets the edge where it is 0.3 m up and 0.4 m before the face.
#[test]
fn a_sphere_cast_meets_a_thin_plate_its_centre_ray_passes_under() {
    let mut world = FlintWorld::new();
    let plate = block(
        &mut world,
        "plate",
        [5.0, 1.3, 0.0],
        [0.05, 2.0, 2.0],
        false,
    );
    let physics = stepped(&mut world);
    let opts = QueryOptions::new();

    let ray = physics.raycast_with([0.0; 3], [1.0, 0.0, 0.0], 20.0, &opts);
    assert!(ray.is_none(), "the centre's ray passes under: {ray:?}");

    let hit = physics
        .sphere_cast([0.0; 3], [2.0, 0.0, 0.0], 20.0, 0.5, &opts)
        .expect("the sphere grazes the plate's edge");
    assert_eq!(hit.entity_id, plate);
    // The face is at x = 4.975; the edge is 0.3 m up, so the centre is
    // sqrt(0.5^2 - 0.3^2) = 0.4 m short of it
    assert!((hit.distance - 4.575).abs() < 1e-3, "{}", hit.distance);
    let [px, py, _] = hit.point;
    assert!(
        (px - 4.975).abs() < 1e-3 && (py - 0.3).abs() < 1e-3,
        "{:?}",
        hit.point
    );
    let [nx, ny, nz] = hit.normal;
    assert!(
        // GJK's normal, within a hundredth
        (nx + 0.8).abs() < 1e-2 && (ny + 0.6).abs() < 1e-2 && nz.abs() < 1e-3,
        "the edge faces the sphere: {:?}",
        hit.normal
    );

    let short = physics.sphere_cast([0.0; 3], [1.0, 0.0, 0.0], 4.5, 0.5, &opts);
    assert!(short.is_none(), "4.5 m stops short: {short:?}");
    let thin = physics.sphere_cast([0.0; 3], [1.0, 0.0, 0.0], 20.0, 0.25, &opts);
    assert!(thin.is_none(), "0.25 m passes under: {thin:?}");
    let none = physics.sphere_cast([0.0; 3], [0.0; 3], 20.0, 0.5, &opts);
    assert!(none.is_none(), "no direction, no sweep");

    let inside = physics
        .sphere_cast([4.8, 0.5, 0.0], [1.0, 0.0, 0.0], 20.0, 0.5, &opts)
        .expect("starts touching");
    assert_eq!((inside.entity_id, inside.distance), (plate, 0.0));
}

/// Crates round a blast at the origin: those within 3 m are found, each
/// once and in id order, a trigger zone only when sensors are asked for,
/// and a named one left out.
#[test]
fn overlap_sphere_finds_the_bodies_in_a_blast_radius() {
    let mut world = FlintWorld::new();
    let near = block(&mut world, "near", [1.0, 0.0, 0.0], [1.0; 3], false);
    let edge = block(&mut world, "edge", [0.0, 0.0, -3.4], [1.0; 3], false);
    let far = block(&mut world, "far", [0.0, 0.0, 3.6], [1.0; 3], false);
    let zone = block(&mut world, "zone", [0.0, 2.0, 0.0], [2.0; 3], true);
    let physics = stepped(&mut world);

    let plain = QueryOptions::new();
    assert_eq!(physics.overlap_sphere([0.0; 3], 3.0, &plain), [near, edge]);
    let with = QueryOptions::new().with_sensors(true);
    assert_eq!(
        physics.overlap_sphere([0.0; 3], 3.0, &with),
        [near, edge, zone]
    );
    let but = QueryOptions::new().ignoring(near);
    assert_eq!(physics.overlap_sphere([0.0; 3], 3.0, &but), [edge]);
    assert!(physics.overlap_sphere([0.0; 3], -1.0, &plain).is_empty());
    // Its near face is 3.1 m away
    assert_eq!(
        physics.overlap_sphere([0.0; 3], 3.2, &plain),
        [near, edge, far]
    );
}

/// A box over a spot to spawn at: room when nothing is inside, the crate
/// when one is, and a layer mask keeps what it names.
#[test]
fn overlap_box_asks_whether_there_is_room() {
    let mut world = FlintWorld::new();
    let crate_ = block(&mut world, "crate", [4.0, 0.5, 0.0], [1.0; 3], false);
    let mut physics = PhysicsSystem::new();
    physics.set_layers(CollisionLayers::new(&["props"]).unwrap());
    let wall = spawn(
        &mut world,
        "wall",
        "[transform]\nposition = [0, 1, 6]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [10, 2, 0.2]\nlayer = \"props\"\n",
    );
    physics.initialize(&mut world).unwrap();
    physics
        .fixed_update(&mut world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();

    let opts = QueryOptions::new();
    assert!(physics
        .overlap_box([0.0, 0.5, 0.0], [1.0, 0.5, 1.0], &opts)
        .is_empty());
    assert_eq!(
        physics.overlap_box([3.2, 0.5, 0.0], [1.0, 0.5, 1.0], &opts),
        [crate_]
    );
    let all = physics.overlap_box([3.0, 1.0, 3.0], [2.0, 1.0, 3.0], &opts);
    assert_eq!(all, [crate_, wall]);
    let props = opts.with_mask(Some(physics.layer_mask(&["props"]).unwrap()));
    assert_eq!(
        physics.overlap_box([3.0, 1.0, 3.0], [2.0, 1.0, 3.0], &props),
        [wall]
    );
}

/// A ray from inside the shooter's own hull meets the hull, or with the
/// shooter ignored, the target beyond.
#[test]
fn a_ray_passes_through_an_ignored_entity() {
    let mut world = FlintWorld::new();
    let ship = block(&mut world, "ship", [0.0; 3], [2.0; 3], false);
    let target = block(&mut world, "target", [10.0, 0.0, 0.0], [1.0; 3], false);
    let physics = stepped(&mut world);
    let opts = QueryOptions::new();
    let inside = physics.raycast_with([0.5, 0.0, 0.0], [1.0, 0.0, 0.0], 50.0, &opts);
    assert_eq!(inside.map(|h| (h.entity_id, h.distance)), Some((ship, 0.0)));
    let past = physics.raycast_with([0.5, 0.0, 0.0], [1.0, 0.0, 0.0], 50.0, &opts.ignoring(ship));
    assert_eq!(past.map(|h| (h.entity_id, h.distance)), Some((target, 9.0)));
}
