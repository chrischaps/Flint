//! The `physics` and `physics_2d` modules through a script (flint-script's
//! tests until #1617): rays with and without physics lent, layer masks, a
//! collider moved to another layer, a swept sphere and the overlaps
//! (#2348), and the gate a run without the module enabled meets.

use super::module::{PHYSICS, PHYSICS_2D};
use super::nav_module::NAV;
use crate::{CollisionLayers, PhysicsSystem};
use flint_core::resources::Resources;
use flint_ecs::FlintWorld;
use flint_runtime::{EventBus, GameStateMachine, PersistentStore};
use flint_script::ScriptSystem;

/// A script system with the package's modules declared, enabled or not.
pub(super) fn system(enabled: bool) -> ScriptSystem {
    let mut system = ScriptSystem::new();
    system.declare_module(&super::module::PHYSICS_MODULE);
    system.declare_module(&super::module::PHYSICS_2D_MODULE);
    system.declare_module(&super::nav_module::NAV_MODULE);
    if enabled {
        system.set_enabled_modules(vec![PHYSICS, PHYSICS_2D, NAV]);
    }
    system
}

/// `physics` as the run's resource.
pub(super) fn lent(physics: PhysicsSystem) -> Resources {
    let mut resources = Resources::new();
    resources.insert(physics);
    resources
}

fn spawn(world: &mut FlintWorld, name: &str, text: &str) -> flint_core::EntityId {
    let id = world.spawn(name).unwrap();
    for (component, data) in text.parse::<toml::Table>().unwrap() {
        world.set_component(id, &component, data).unwrap();
    }
    id
}

#[test]
fn a_ray_with_no_physics_lent_answers_unit() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = Resources::new();
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let kind: String = system.with_world(&mut world, |rhai| {
        rhai.eval("type_of(raycast(0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 100.0))")
            .unwrap()
    });
    assert_eq!(kind, "()");
}

/// A run that hasn't enabled the module (its scene was entered without the
/// package's subsystem) gets the gate's error, naming when it is enabled.
#[test]
fn a_ray_where_the_module_is_not_enabled_says_so() {
    let mut system = system(false);
    let mut world = FlintWorld::new();
    let err = system.with_world(&mut world, |rhai| {
        rhai.eval::<rhai::Dynamic>("raycast(0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 100.0)")
            .unwrap_err()
            .to_string()
    });
    assert!(err.contains("physics module is not enabled"), "{err}");
    assert!(err.contains("the run has the physics package"), "{err}");
}

/// A wall behind a pane of glass, each on its own layer (#729): a script's
/// `raycast` meets the glass, or with a mask the wall, and an unknown
/// layer is a script error naming the nearest.
#[test]
fn a_script_raycast_takes_a_layer_mask() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let mut physics = PhysicsSystem::new();
    physics.set_layers(CollisionLayers::new(&["glass", "wall"]).unwrap());
    for (name, x, w, layer) in [("glass", 5.0, 0.1, "glass"), ("wall", 10.0, 1.0, "wall")] {
        let text = format!(
            "[transform]\nposition = [{x}, 0, 0]\n[rigidbody]\nbody_type = \"static\"\n\
             [collider]\nshape = \"box\"\nsize = [{w}, 4, 4]\nlayer = \"{layer}\"\n"
        );
        spawn(&mut world, name, &text);
    }
    physics.initialize(&mut world).unwrap();
    physics
        .fixed_update(&mut world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
    let resources = lent(physics);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let (text, err) = system.with_world(&mut world, |rhai| {
        let names: rhai::Array = rhai
            .eval(
                r#"
                let plain = raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0);
                let walls = raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, "wall");
                let both = raycast(0, 0, 0, 1, 0, 0, 50, ["wall", "glass"]);
                let none = raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, []);
                [entity_name(plain.entity), entity_name(walls.entity), entity_name(both.entity),
                 type_of(none), collision_layers()]
            "#,
            )
            .unwrap();
        let text: Vec<String> = names.iter().map(|v| v.to_string()).collect();
        let err = rhai
            .eval::<rhai::Dynamic>(r#"raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, "wal")"#)
            .unwrap_err()
            .to_string();
        (text, err)
    });
    assert_eq!(
        text,
        [
            "glass",
            "wall",
            "glass",
            "()",
            "[\"default\", \"glass\", \"wall\"]"
        ]
    );
    assert!(err.contains("`wal` is not a collision layer"), "{err}");
    assert!(err.contains("did you mean `wall`?"), "{err}");
}

/// A ball over a floor that leaves `ghost` out (#1221): a script that puts
/// the ball on `ghost` mid-fall sees it fall through, and one that names a
/// layer that isn't, or an entity with no collider, is told at the call.
#[test]
fn a_script_moves_a_collider_to_another_layer() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let mut physics = PhysicsSystem::new();
    physics.set_layers(CollisionLayers::new(&["world", "ghost"]).unwrap());
    spawn(
        &mut world,
        "floor",
        "[transform]\nposition = [0, 0, 0]\n[rigidbody]\nbody_type = \"static\"\n\
         [collider]\nshape = \"box\"\nsize = [20, 1, 20]\nlayer = \"world\"\n\
         mask = [\"default\", \"world\"]\n",
    );
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0, 4, 0]\n[rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [1, 1, 1]\n",
    );
    let marker = spawn(&mut world, "marker", "[transform]\nposition = [0, 0, 0]\n");
    physics.initialize(&mut world).unwrap();
    let mut bus = EventBus::new();
    for _ in 0..20 {
        physics
            .fixed_update(&mut world, 1.0 / 60.0, &mut bus)
            .unwrap();
    }
    let mut resources = lent(physics);
    {
        let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
        let _scope = system.state_scope(&mut sm, &mut store, &resources);
        system.with_world(&mut world, |rhai| {
            rhai.run(r#"set_collision_layer(get_entity("ball"), "ghost")"#)
                .unwrap();
            let err = rhai
                .eval::<rhai::Dynamic>(r#"set_collision_layer(get_entity("ball"), "gohst")"#)
                .unwrap_err()
                .to_string();
            assert!(err.contains("did you mean `ghost`?"), "{err}");
            let err = rhai
                .eval::<rhai::Dynamic>(r#"set_collision_mask(get_entity("ball"), ["world", 3])"#)
                .unwrap_err()
                .to_string();
            assert!(err.contains("a mask is layer names"), "{err}");
            let err = rhai
                .eval::<rhai::Dynamic>(r#"set_collision_layer(get_entity("marker"), "ghost")"#)
                .unwrap_err()
                .to_string();
            assert!(err.contains("`marker` has no collider"), "{err}");
            rhai.run(r#"set_collision_mask(get_entity("ball"), "ghost")"#)
                .unwrap();
        });
    }
    let col = world.get_component(ball, "collider").unwrap();
    assert_eq!(col["layer"].as_str(), Some("ghost"));
    assert_eq!(col["mask"].as_array().unwrap().len(), 1);
    assert!(world.get_component(marker, "collider").is_none());
    let physics = crate::of_mut(&mut resources).unwrap();
    for _ in 0..100 {
        physics
            .fixed_update(&mut world, 1.0 / 60.0, &mut bus)
            .unwrap();
    }
    let y = world.get_transform(ball).unwrap().position.y;
    assert!(y < -3.0, "the ghost fell through the floor: y = {y}");
}

/// `set_velocity_2d` queues the package's push, marked for this frame's
/// steps (#1648, #1761); `get_velocity_2d` of a body with none is `()`.
#[test]
fn set_velocity_2d_is_the_packages_command() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    spawn(&mut world, "puck", "[transform]\nposition = [0, 0, 0]\n");
    let resources = lent(PhysicsSystem::new());
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let kind: String = system.with_world(&mut world, |rhai| {
        rhai.run(r#"set_velocity_2d(get_entity("puck"), 3.0, -1.5)"#)
            .unwrap();
        rhai.eval(r#"type_of(get_velocity_2d(get_entity("puck")))"#)
            .unwrap()
    });
    assert_eq!(kind, "()");
    let commands = system.drain_commands();
    let [flint_script::context::ScriptCommand::Module(command)] = commands.as_slice() else {
        panic!("one module command: {commands:?}");
    };
    assert_eq!(command.function(), "set_velocity_2d");
    assert!(command.is_before_steps());
    let p = command.payload::<super::BodyPush>().unwrap();
    assert_eq!(
        (p.entity, p.push),
        (
            world.get_id("puck").unwrap(),
            crate::Push::Velocity([3.0, -1.5, 0.0])
        )
    );
}

/// Each push function (#1761) queues the package's push, marked for this
/// frame's steps (#1648), in world space and SI: a spin from degrees to
/// radians, a force and a torque as impulses of this frame's
/// `delta_time`. Nothing else is queued.
#[test]
fn each_push_function_queues_its_push_for_this_frames_steps() {
    use crate::Push;
    let mut system = system(true);
    let mut world = FlintWorld::new();
    spawn(&mut world, "ball", "[transform]\nposition = [0, 0, 0]\n");
    let resources = lent(PhysicsSystem::new());
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let input = flint_runtime::InputState::default();
    system.provide_context(&input, &[], 1.0, 0.25);
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    system.with_world(&mut world, |rhai| {
        rhai.run(
            r#"let b = get_entity("ball");
            apply_impulse(b, 1.0, 2.0, 3.0);
            apply_torque_impulse(b, 0.0, 1.0, 0.0);
            apply_force(b, 0.0, 8.0, 0.0);
            apply_torque(b, 4.0, 0.0, 0.0);
            set_velocity(b, 5.0, 6.0, 7);
            set_angular_velocity(b, 0.0, 180.0, 0.0);"#,
        )
        .unwrap();
    });
    let id = world.get_id("ball").unwrap();
    let pi = std::f32::consts::PI;
    let expected = [
        ("apply_impulse", Push::Impulse([1.0, 2.0, 3.0])),
        ("apply_torque_impulse", Push::TorqueImpulse([0.0, 1.0, 0.0])),
        ("apply_force", Push::Impulse([0.0, 2.0, 0.0])),
        ("apply_torque", Push::TorqueImpulse([1.0, 0.0, 0.0])),
        ("set_velocity", Push::Velocity([5.0, 6.0, 7.0])),
        (
            "set_angular_velocity",
            Push::AngularVelocity([0.0, pi, 0.0]),
        ),
    ];
    let before = system.drain_before_steps();
    assert!(system.drain_commands().is_empty(), "all marked");
    assert_eq!(before.len(), expected.len(), "{before:?}");
    for (command, (function, push)) in before.iter().zip(expected) {
        let flint_script::context::ScriptCommand::Module(command) = command else {
            panic!("a module command: {command:?}");
        };
        assert_eq!(command.function(), function);
        assert!(command.is_before_steps());
        let p = command.payload::<super::BodyPush>().unwrap();
        assert_eq!(p.entity, id);
        assert_eq!(p.push, push, "{function}");
    }
}

/// `get_velocity` and `get_angular_velocity` read the body as of the last
/// step, `#{x, y, z}`, the spin in degrees a second; an entity with no
/// body reads `()`.
#[test]
fn get_velocity_reads_the_last_step() {
    let mut world = FlintWorld::new();
    let ball = spawn(
        &mut world,
        "ball",
        "[transform]\nposition = [0, 10, 0]\n\
         [rigidbody]\nbody_type = \"dynamic\"\n\
         [collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n",
    );
    spawn(&mut world, "lone", "[transform]\nposition = [0, 0, 0]\n");
    let mut physics = PhysicsSystem::new();
    physics.initialize(&mut world).unwrap();
    physics.push(ball, crate::Push::AngularVelocity([0.0, 0.0, 1.0]));
    let mut bus = EventBus::new();
    for _ in 0..30 {
        physics
            .fixed_update(&mut world, 1.0 / 60.0, &mut bus)
            .unwrap();
    }
    let mut system = system(true);
    let resources = lent(physics);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let read: rhai::Array = system.with_world(&mut world, |rhai| {
        rhai.eval(
            r#"let v = get_velocity(get_entity("ball"));
            let w = get_angular_velocity(get_entity("ball"));
            [v.y, w.z, type_of(get_velocity(get_entity("lone")))]"#,
        )
        .unwrap()
    });
    let vy = read[0].as_float().unwrap();
    let spin = read[1].as_float().unwrap();
    assert!((vy + 9.81 * 0.5).abs() < 1e-3, "g t after 0.5 s: {vy}");
    assert!((spin - 1f64.to_degrees()).abs() < 0.01, "{spin} deg/s");
    assert_eq!(read[2].clone().into_string().unwrap(), "()");
}

/// `set_gravity` (#1774) queues the package's command for this frame's
/// steps, and a number that isn't finite is a script error; `get_gravity`
/// reads the world's, `()` with no physics lent.
#[test]
fn set_gravity_queues_the_world_change_and_get_gravity_reads_it() {
    let mut world = FlintWorld::new();
    let mut physics = PhysicsSystem::new();
    physics.set_gravity([0.0, -1.62, 0.0]);
    let resources = lent(physics);
    let mut system = system(true);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    {
        let _scope = system.state_scope(&mut sm, &mut store, &resources);
        let (y, err) = system.with_world(&mut world, |rhai| {
            let y: f64 = rhai
                .eval("set_gravity(2, -3.71, 0.0); get_gravity().y")
                .unwrap();
            let err = rhai
                .run("set_gravity(0.0, 1.0 / 0.0, 0.0)")
                .unwrap_err()
                .to_string();
            (y, err)
        });
        assert!((y + 1.62).abs() < 1e-6, "the world's until the step: {y}");
        assert!(err.contains("not three finite numbers"), "{err}");
    }
    let before = system.drain_before_steps();
    assert_eq!(before.len(), 1, "{before:?}");
    let flint_script::context::ScriptCommand::Module(command) = &before[0] else {
        panic!("a module command: {:?}", before[0]);
    };
    assert_eq!(command.function(), "set_gravity");
    assert!(command.is_before_steps());
    let g = command.payload::<super::module::SetGravity>().unwrap();
    assert_eq!(g.0, [2.0, -3.71, 0.0]);

    let none = Resources::new();
    let _scope = system.state_scope(&mut sm, &mut store, &none);
    let kind: String = system.with_world(&mut world, |rhai| {
        rhai.eval("type_of(get_gravity())").unwrap()
    });
    assert_eq!(kind, "()");
}

/// A world of `(name, text)` entities, stepped once so Rapier's query
/// pipeline holds them, lent to a script system.
fn stepped(layers: &[&str], entities: &[(&str, String)]) -> (FlintWorld, Resources) {
    let mut world = FlintWorld::new();
    let mut physics = PhysicsSystem::new();
    physics.set_layers(CollisionLayers::new(layers).unwrap());
    for (name, text) in entities {
        spawn(&mut world, name, text);
    }
    physics.initialize(&mut world).unwrap();
    physics
        .fixed_update(&mut world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
    (world, lent(physics))
}

/// A body's three tables: where, what kind, and its collider's lines.
fn body(at: [f32; 3], kind: &str, collider: &str) -> String {
    format!(
        "[transform]\nposition = [{}, {}, {}]\n[rigidbody]\nbody_type = \"{kind}\"\n[collider]\n{collider}\n",
        at[0], at[1], at[2]
    )
}

/// The names of a script's array of entities, as it gave them.
fn names_of(world: &FlintWorld, list: &rhai::Array) -> Vec<String> {
    list.iter()
        .map(|v| flint_core::EntityId::from_raw(v.as_int().unwrap() as u64))
        .map(|id| world.get_name(id).unwrap().to_string())
        .collect()
}

/// #2348's first box: a plate 5 cm thick whose lower edge is 0.3 m above a
/// line. A ray along the line passes under it; a sphere of radius 0.5 swept
/// along it touches the edge when its centre is 0.4 m short of the plate's
/// face (a 3-4-5 triangle), and says where and which way the surface faces.
#[test]
fn a_sphere_swept_past_a_thin_plate_meets_it_where_a_ray_does_not() {
    let plate = body(
        [5.0, 1.3, 0.0],
        "static",
        "shape = \"box\"\nsize = [0.05, 2, 2]",
    );
    let (mut world, resources) = stepped(&[], &[("plate", plate)]);
    let mut system = system(true);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let read: rhai::Array = system.with_world(&mut world, |rhai| {
        rhai.eval(
            r#"
            let ray = raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0);
            // A direction of any length: the distance is still metres
            let hit = sphere_cast(0.0, 0.0, 0.0, 3.0, 0.0, 0.0, 50.0, 0.5);
            let short = sphere_cast(0, 0, 0, 1, 0, 0, 4.5, 0.5);
            let thin = sphere_cast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, 0.25);
            let inside = sphere_cast(4.9, 0.1, 0.0, 1.0, 0.0, 0.0, 50.0, 0.5);
            [type_of(ray), entity_name(hit.entity), hit.distance,
             hit.point_x, hit.point_y, hit.point_z,
             hit.normal_x, hit.normal_y, hit.normal_z,
             type_of(short), type_of(thin), inside.distance, entity_name(inside.entity)]
        "#,
        )
        .unwrap()
    });
    assert_eq!(read[0].to_string(), "()", "the ray passes under the plate");
    assert_eq!(read[1].to_string(), "plate");
    let n = |i: usize| read[i].as_float().unwrap();
    assert!((n(2) - 4.575).abs() < 2e-3, "distance {}", n(2));
    let point = [n(3), n(4), n(5)];
    assert!((point[0] - 4.975).abs() < 2e-3, "{point:?}");
    assert!((point[1] - 0.3).abs() < 2e-3, "{point:?}");
    assert!(point[2].abs() < 2e-3, "{point:?}");
    let normal = [n(6), n(7), n(8)];
    assert!((normal[0] + 0.8).abs() < 5e-3, "{normal:?}");
    assert!((normal[1] + 0.6).abs() < 5e-3, "{normal:?}");
    assert!(normal[2].abs() < 5e-3, "{normal:?}");
    assert_eq!(read[9].to_string(), "()", "4.5 m is short of it");
    assert_eq!(read[10].to_string(), "()", "a 0.25 m sphere passes under");
    assert_eq!(n(11), 0.0, "one that starts touching meets it at once");
    assert_eq!(read[12].to_string(), "plate");
}

/// #2348's blast: four ships round a point, a rock and a trigger volume.
/// `overlap_sphere` finds the solid ones in reach in name order whatever
/// order they were made in, a mask keeps a layer, `ignore` leaves entities
/// out, a sensor is found only when asked, and `overlap_box` is the same
/// question of a box. A swept sphere takes the same filter.
#[test]
fn overlaps_find_what_is_in_reach_in_name_order() {
    let ship = "shape = \"sphere\"\nsize = [2, 2, 2]\nlayer = \"ship\"";
    let rock = "shape = \"box\"\nsize = [4, 4, 4]\nlayer = \"rock\"";
    let zone = "shape = \"box\"\nsize = [6, 6, 6]\nis_sensor = true";
    let entities = [
        ("wasp", body([3.0, 0.0, 0.0], "kinematic", ship)),
        ("dart", body([-4.0, 0.0, 0.0], "kinematic", ship)),
        ("far", body([40.0, 0.0, 0.0], "kinematic", ship)),
        ("atropos", body([0.0, 5.0, 0.0], "kinematic", ship)),
        ("boulder", body([0.0, 0.0, 6.0], "static", rock)),
        ("zone", body([0.0, -6.0, 0.0], "static", zone)),
    ];
    let (mut world, resources) = stepped(&["ship", "rock"], &entities);
    let mut system = system(true);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let (lists, errors) = system.with_world(&mut world, |rhai| {
        let lists: rhai::Array = rhai
            .eval(
                r#"
                let wasp = get_entity("wasp");
                let dart = get_entity("dart");
                [overlap_sphere(0.0, 0.0, 0.0, 5.0),
                 overlap_sphere(0, 0, 0, 5, "ship"),
                 overlap_sphere(0.0, 0.0, 0.0, 5.0, ["rock"]),
                 overlap_sphere(0.0, 0.0, 0.0, 5.0, #{sensors: true}),
                 overlap_sphere(0.0, 0.0, 0.0, 5.0, #{mask: "ship", ignore: wasp}),
                 overlap_sphere(0.0, 0.0, 0.0, 5.0, #{ignore: [wasp, dart, -1]}),
                 overlap_sphere(0.0, 0.0, 0.0, 2.9),
                 overlap_sphere(0.0, 0.0, 0.0, 100.0, []),
                 overlap_box(0.0, 0.0, 0.0, 4.5, 1.0, 1.0),
                 overlap_box(0.0, 0.0, 0.0, 1.0, 1.0, 5.0, "ship"),
                 overlap_box(0, -6, 0, 1, 1, 1, #{sensors: true}),
                 [sphere_cast(-20.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, 0.5).entity],
                 [sphere_cast(-20.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, 0.5, #{ignore: dart}).entity],
                 [sphere_cast(0.0, 0.0, -20.0, 0.0, 0.0, 1.0, 50.0, 0.5, "rock").entity],
                 [raycast(-20.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, #{ignore: dart, mask: ["ship"]}).entity],
                 [type_of(sphere_cast(0.0, 20.0, 0.0, 0.0, -1.0, 0.0, 12.0, 0.5, #{sensors: false, ignore: get_entity("atropos")}))],
                 [sphere_cast(0.0, -20.0, 0.0, 0.0, 1.0, 0.0, 50.0, 0.5).entity]]
            "#,
            )
            .unwrap();
        let mut errors = Vec::new();
        for source in [
            r#"overlap_sphere(0.0, 0.0, 0.0, 5.0, "shp")"#,
            r#"sphere_cast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, 0.5, "shp")"#,
            r#"overlap_box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0, #{mask: "shp"})"#,
            r#"overlap_sphere(0.0, 0.0, 0.0, 5.0, #{ingore: 3})"#,
            r#"overlap_sphere(0.0, 0.0, 0.0, 5.0, #{ignore: "wasp"})"#,
            r#"overlap_sphere(0.0, 0.0, 0.0, 5.0, #{sensors: 1})"#,
            r#"raycast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 50.0, "shp")"#,
        ] {
            let err = rhai.eval::<rhai::Dynamic>(source).unwrap_err();
            errors.push(err.to_string());
        }
        (lists, errors)
    });
    let names: Vec<Vec<String>> = lists
        .iter()
        .map(|list| match list.read_lock::<rhai::Array>() {
            Some(list) if list.iter().all(|v| v.is_int()) => names_of(&world, &list),
            Some(list) => list.iter().map(|v| v.to_string()).collect(),
            None => panic!("an array: {list}"),
        })
        .collect();
    let expected: [&[&str]; 17] = [
        &["atropos", "boulder", "dart", "wasp"],
        &["atropos", "dart", "wasp"],
        &["boulder"],
        &["atropos", "boulder", "dart", "wasp", "zone"],
        &["atropos", "dart"],
        &["atropos", "boulder"],
        &["wasp"],
        &[],
        &["dart", "wasp"],
        &[],
        &["zone"],
        &["dart"],
        &["wasp"],
        &["boulder"],
        &["wasp"],
        &["()"],
        &["zone"],
    ];
    for (i, (got, want)) in names.iter().zip(expected).enumerate() {
        assert_eq!(got, want, "query {i}");
    }
    assert_eq!(names.len(), expected.len());
    // A mask naming an unknown layer: `raycast`'s words (the last is its own)
    for err in [&errors[0], &errors[1], &errors[2], &errors[6]] {
        assert!(err.contains("`shp` is not a collision layer"), "{err}");
        assert!(err.contains("did you mean `ship`?"), "{err}");
    }
    assert!(errors[3].contains("`ingore` is not a query option"), "{}", errors[3]);
    assert!(errors[3].contains("`mask`, `ignore` and `sensors`"), "{}", errors[3]);
    assert!(errors[4].contains("`ignore` is an entity or an array of entities"), "{}", errors[4]);
    assert!(errors[5].contains("`sensors` is true or false"), "{}", errors[5]);
}

/// A kinematic ship a script moves with `set_position` is found where it
/// was put once a step has run, as a ray finds it: the step poses the
/// kinematic bodies and brings the query pipeline up to them.
#[test]
fn a_query_finds_a_kinematic_body_where_a_script_last_put_it() {
    let ship = "shape = \"sphere\"\nsize = [2, 2, 2]\nlayer = \"ship\"";
    let entities = [("wasp", body([0.0, 0.0, 0.0], "kinematic", ship))];
    let (mut world, mut resources) = stepped(&["ship"], &entities);
    let mut system = system(true);
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let ask = r#"[overlap_sphere(0.0, 0.0, 0.0, 2.0).len(), overlap_sphere(300.0, 40.0, -7.0, 2.0).len(),
                  type_of(sphere_cast(300.0, 40.0, -50.0, 0.0, 0.0, 1.0, 100.0, 0.5)),
                  type_of(raycast(300.0, 40.0, -50.0, 0.0, 0.0, 1.0, 100.0))]"#;
    let before: rhai::Array = {
        let _scope = system.state_scope(&mut sm, &mut store, &resources);
        system.with_world(&mut world, |rhai| {
            rhai.run(r#"set_position(get_entity("wasp"), 300.0, 40.0, -7.0)"#)
                .unwrap();
            rhai.eval(ask).unwrap()
        })
    };
    let text = |a: &rhai::Array| a.iter().map(|v| v.to_string()).collect::<Vec<_>>();
    assert_eq!(text(&before), ["1", "0", "()", "()"], "the last step's");
    crate::of_mut(&mut resources)
        .unwrap()
        .fixed_update(&mut world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let after: rhai::Array = system.with_world(&mut world, |rhai| rhai.eval(ask).unwrap());
    assert_eq!(text(&after), ["0", "1", "map", "map"]);
}

/// With no physics lent (a capture) the three ask nothing and find
/// nothing, as a ray does.
#[test]
fn shape_queries_with_no_physics_lent_find_nothing() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = Resources::new();
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let read: rhai::Array = system.with_world(&mut world, |rhai| {
        rhai.eval(
            r#"[type_of(sphere_cast(0.0, 0.0, 0.0, 0.0, 0.0, 1.0, 100.0, 0.5, "ship")),
                overlap_sphere(0.0, 0.0, 0.0, 5.0, "ship").len(),
                overlap_box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0).len()]"#,
        )
        .unwrap()
    });
    let text: Vec<String> = read.iter().map(|v| v.to_string()).collect();
    assert_eq!(text, ["()", "0", "0"]);
}
