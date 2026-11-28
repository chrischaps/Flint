//! `rigidbody.mass` is the body's whole mass, whatever its collider's size
//! (#1762): the collider carries none, and the body carries the mass in the
//! collider's shape, its centre and inertia.

use super::*;
use flint_runtime::EventBus;
use rapier3d::prelude::MassProperties;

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

fn body(sys: &PhysicsSystem, id: EntityId) -> &rapier3d::prelude::RigidBody {
    &sys.bodies()[sys.body_of(id).unwrap()]
}

/// A weightless dynamic box of `size` and `mass`, with whatever else `more`
/// adds to its tables.
fn crate_of(x: f32, size: f32, mass: &str, more: &str) -> String {
    format!(
        "[transform]\nposition = [{x}, 0, 0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\ngravity_scale = 0.0\n{mass}\n\
         [collider]\nshape = \"box\"\nsize = [{size}, {size}, {size}]\n{more}\n"
    )
}

fn close(a: f32, b: f32) -> bool {
    (a - b).abs() <= 1e-4 * b.abs().max(1.0)
}

// ----------------------------------------------------------------------
// Done when: a body's Rapier mass equals `rigidbody.mass` whatever its
// collider's size
// ----------------------------------------------------------------------

#[test]
fn a_bodys_mass_is_its_rigidbody_mass_whatever_its_colliders_size() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let sizes = [0.1, 0.5, 1.0, 2.0, 4.0];
    let ids: Vec<_> = sizes
        .iter()
        .enumerate()
        .map(|(i, &size)| {
            spawn(
                &mut world,
                &format!("crate{i}"),
                &crate_of(i as f32 * 6.0, size, "mass = 1.5", ""),
            )
        })
        .collect();
    let sphere = spawn(
        &mut world,
        "sphere",
        "[transform]\nposition = [0, 10, 0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\ngravity_scale = 0.0\nmass = 25.0\n\
         [collider]\nshape = \"sphere\"\nsize = [1, 1, 1]\n",
    );
    sys.initialize(&mut world).unwrap();
    let m = body(&sys, ids[0]).mass();
    assert!(
        close(m, 1.5),
        "the mass is there before the first step: {m} kg"
    );
    steps(&mut sys, &mut world, 1);

    for (&id, size) in ids.iter().zip(sizes) {
        let m = body(&sys, id).mass();
        assert!(
            close(m, 1.5),
            "a {size} m box with mass = 1.5 weighs {m} kg"
        );
    }
    // Cascade's wrecking ball: 25 kg, where it was 25.09
    let m = body(&sys, sphere).mass();
    assert!(close(m, 25.0), "the 25 kg sphere weighs {m} kg");
}

#[test]
fn a_box_keeps_its_shapes_inertia_and_centre_at_its_mass() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(
        &mut world,
        "plank",
        "[transform]\nposition = [0, 0, 0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\ngravity_scale = 0.0\nmass = 3.0\n\
         [collider]\nshape = \"box\"\nsize = [4, 0.5, 1]\noffset = [0, 1, 0]\n",
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);

    let local = body(&sys, id).mass_properties().local_mprops;
    let com = local.local_com;
    assert!(
        close(com.x, 0.0) && close(com.y, 1.0) && close(com.z, 0.0),
        "the centre is the collider's, at its offset: {com:?}"
    );
    // A solid box: I = m/12 (b^2 + c^2) about each axis
    let (w, h, l, m) = (4.0f32, 0.5f32, 1.0f32, 3.0f32);
    let want = [
        m / 12.0 * (h * h + l * l),
        m / 12.0 * (w * w + l * l),
        m / 12.0 * (w * w + h * h),
    ];
    let mut got: Vec<f32> = local.principal_inertia().iter().copied().collect();
    let mut want = want.to_vec();
    got.sort_by(f32::total_cmp);
    want.sort_by(f32::total_cmp);
    for (g, w) in got.iter().zip(&want) {
        assert!(
            close(*g, *w),
            "inertia {got:?}, a 3 kg 4 x 0.5 x 1 box is {want:?}"
        );
    }
}

#[test]
fn a_sensor_body_weighs_its_mass_too() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(
        &mut world,
        "s",
        &crate_of(0.0, 2.0, "mass = 0.5", "is_sensor = true"),
    );
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);
    let m = body(&sys, id).mass();
    assert!(
        close(m, 0.5),
        "a 2 m sensor box with mass = 0.5 weighs {m} kg"
    );
}

#[test]
fn no_mass_and_a_zero_mass_weigh_the_default_kilogram() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let unsaid = spawn(&mut world, "unsaid", &crate_of(0.0, 3.0, "", ""));
    let zero = spawn(&mut world, "zero", &crate_of(8.0, 3.0, "mass = 0.0", ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);
    for (name, id) in [("unsaid", unsaid), ("zero", zero)] {
        let m = body(&sys, id).mass();
        assert!(close(m, 1.0), "{name}: a 3 m box weighs {m} kg, not 1");
    }
}

// ----------------------------------------------------------------------
// A remade shape keeps the mass, and a package's own mass stays
// ----------------------------------------------------------------------

#[test]
fn a_rescaled_body_keeps_its_mass_and_takes_the_new_shapes_inertia() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "grows", &crate_of(0.0, 1.0, "mass = 2.0", ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);
    let before = body(&sys, id)
        .mass_properties()
        .local_mprops
        .principal_inertia();

    let scale: toml::Value = toml::Value::Array(vec![toml::Value::Float(3.0); 3]);
    world.set_field(id, "transform", "scale", scale).unwrap();
    steps(&mut sys, &mut world, 1);

    let b = body(&sys, id);
    assert!(
        close(b.mass(), 2.0),
        "three times the size, still 2 kg: {}",
        b.mass()
    );
    let after = b.mass_properties().local_mprops.principal_inertia();
    // The same mass three times as wide: nine times the inertia
    assert!(
        close(after.x, before.x * 9.0),
        "inertia {before:?} -> {after:?}, nine times as much"
    );
}

#[test]
fn a_packages_own_mass_survives_a_rescale() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    let id = spawn(&mut world, "kart", &crate_of(0.0, 1.0, "", ""));
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 1);

    // What the vehicle does: the body's mass, centre and inertia, its own
    let own = MassProperties::new(
        rapier3d::prelude::point![0.0, -0.25, 0.0],
        150.0,
        rapier3d::prelude::vector![10.0, 12.0, 4.0],
    );
    let handle = sys.body_of(id).unwrap();
    sys.bodies_mut()[handle].set_additional_mass_properties(own, true);
    steps(&mut sys, &mut world, 1);
    assert!(
        close(body(&sys, id).mass(), 150.0),
        "the package's 150 kg replaces the rigidbody's, the collider adds nothing: {}",
        body(&sys, id).mass()
    );

    let scale: toml::Value = toml::Value::Array(vec![toml::Value::Float(2.0); 3]);
    world.set_field(id, "transform", "scale", scale).unwrap();
    steps(&mut sys, &mut world, 1);
    let b = body(&sys, id);
    assert!(
        close(b.mass(), 150.0),
        "still the package's 150 kg: {}",
        b.mass()
    );
    let com = b.mass_properties().local_mprops.local_com;
    assert!(close(com.y, -0.25), "and its centre: {com:?}");
}

// ----------------------------------------------------------------------
// Done when: the seesaw tips to the right
// ----------------------------------------------------------------------

/// The issue's seesaw: a plank on a hinge with a box at each end, 1.5 m
/// out. The left box is 1 m and 1 kg, the right 0.5 m and 1.5 kg: by mass
/// the right is heavier, by volume (as it was) the left.
#[test]
fn the_seesaw_tips_toward_the_heavier_box_not_the_bigger_one() {
    let mut world = FlintWorld::new();
    let mut sys = PhysicsSystem::new();
    spawn(
        &mut world,
        "pivot",
        "[transform]\nposition = [0, 2, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [0.1, 0.1, 0.1]\n",
    );
    let plank = spawn(
        &mut world,
        "plank",
        "[transform]\nposition = [0, 2, 0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\nmass = 1.0\n\
         [collider]\nshape = \"box\"\nsize = [4, 0.1, 0.6]\nfriction = 1.0\n\
         [joint]\ntype = \"hinge\"\nparent = \"pivot\"\naxis = [0, 0, 1]\n",
    );
    for (name, x, size, mass) in [("left", -1.5, 1.0, 1.0), ("right", 1.5, 0.5, 1.5)] {
        let y = 2.0 + 0.05 + size / 2.0;
        spawn(
            &mut world,
            name,
            &format!(
                "[transform]\nposition = [{x}, {y}, 0]\n\
                 [rigidbody]\nbody_type = \"dynamic\"\nmass = {mass}\n\
                 [collider]\nshape = \"box\"\nsize = [{size}, {size}, {size}]\nfriction = 1.0\n"
            ),
        );
    }
    sys.initialize(&mut world).unwrap();
    steps(&mut sys, &mut world, 90);

    // A turn about +z lifts +x: the right end down is a negative z
    let q = body(&sys, plank).rotation().quaternion().coords;
    assert!(
        q.z < -0.05,
        "after 1.5 s the plank should tip right, toward the 1.5 kg box: quat z = {}",
        q.z
    );
}
