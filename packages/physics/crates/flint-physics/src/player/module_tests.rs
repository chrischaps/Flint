//! The `physics` and `physics_2d` modules through a script (flint-script's
//! tests until #1617): rays with and without physics lent, layer masks, a
//! collider moved to another layer, a capture's project layers (#2342), and
//! the gate a run without the module enabled meets.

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

/// A world of static boxes, each `(name, position, size, extra collider
/// lines)`, made and stepped once on `layers`, lent to scripts.
fn queried(
    world: &mut FlintWorld,
    layers: &[&str],
    boxes: &[(&str, [f32; 3], [f32; 3], &str)],
) -> Resources {
    let mut physics = PhysicsSystem::new();
    physics.set_layers(CollisionLayers::new(layers).unwrap());
    for (name, at, size, extra) in boxes {
        let text = format!(
            "[transform]\nposition = {at:?}\n[rigidbody]\nbody_type = \"static\"\n\
             [collider]\nshape = \"box\"\nsize = {size:?}\n{extra}\n"
        );
        spawn(world, name, &text);
    }
    physics.initialize(world).unwrap();
    physics
        .fixed_update(world, 1.0 / 60.0, &mut EventBus::new())
        .unwrap();
    lent(physics)
}

/// The script's answers, each `to_string`ed, of `script` (an array).
fn answers(system: &mut ScriptSystem, world: &mut FlintWorld, script: &str) -> Vec<String> {
    system.with_world(world, |rhai| {
        let list: rhai::Array = rhai.eval(script).unwrap();
        list.iter().map(|v| v.to_string()).collect()
    })
}

/// #2348: a bolt 0.5 m round flown past a thin plate it would graze. The
/// ray along its centre passes under; `sphere_cast` reports the plate.
#[test]
fn a_sphere_cast_reports_a_plate_its_centre_ray_misses() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = queried(
        &mut world,
        &[],
        &[("plate", [5.0, 1.3, 0.0], [0.05, 2.0, 2.0], "")],
    );
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let got = answers(
        &mut system,
        &mut world,
        r#"
        let ray = raycast(0, 0, 0, 1, 0, 0, 20);
        let bolt = sphere_cast(0, 0, 0, 1, 0, 0, 20, 0.5);
        [type_of(ray), entity_name(bolt.entity), (bolt.distance * 1000.0).round() / 1000.0,
         type_of(sphere_cast(0.0, 0.0, 0.0, 1.0, 0.0, 0.0, 4.0, 0.5))]
        "#,
    );
    assert_eq!(got, ["()", "plate", "4.575", "()"]);
}

/// #2348: a blast at the origin finds the crates within its radius in name
/// order (spawned the other way round), a trigger zone only with
/// `sensors: true`, and passes through what `ignore` names.
#[test]
fn overlap_sphere_finds_a_blasts_crates_in_name_order() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = queried(
        &mut world,
        &[],
        &[
            ("zeta", [1.0, 0.0, 0.0], [1.0; 3], ""),
            ("beta", [0.0, 0.0, -2.0], [1.0; 3], ""),
            ("alpha", [-2.0, 0.0, 0.0], [1.0; 3], ""),
            ("far", [9.0, 0.0, 0.0], [1.0; 3], ""),
            ("zone", [0.0, 2.0, 0.0], [2.0; 3], "is_sensor = true"),
        ],
    );
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let got = answers(
        &mut system,
        &mut world,
        r#"
        fn names(ids) { ids.map(|id| entity_name(id)) }
        let z = get_entity("zeta");
        [names(overlap_sphere(0, 0, 0, 3)),
         names(overlap_sphere(0, 0, 0, 3, #{sensors: true})),
         names(overlap_sphere(0, 0, 0, 3, #{ignore: z})),
         names(overlap_sphere(0, 0, 0, 3, #{ignore: [z, get_entity("alpha")], sensors: true})),
         names(overlap_box(0.0, 0.0, 0.0, 1.0, 1.0, 1.0)),
         names(overlap_box(5, 0, 0, 1, 1, 1))]
        "#,
    );
    assert_eq!(
        got,
        [
            r#"["alpha", "beta", "zeta"]"#,
            r#"["alpha", "beta", "zeta", "zone"]"#,
            r#"["alpha", "beta"]"#,
            r#"["beta", "zone"]"#,
            r#"["zeta"]"#,
            "[]",
        ]
    );
}

/// #2348: a mask naming an unknown layer is an error in `raycast`'s words,
/// whether it is the last argument or an options map's `mask`, and an
/// option that isn't one, or a size under 0, is an error too.
#[test]
fn a_shape_querys_unknown_layer_is_an_error_in_raycasts_words() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = queried(
        &mut world,
        &["glass", "wall"],
        &[("wall", [5.0, 0.0, 0.0], [1.0; 3], "layer = \"wall\"")],
    );
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let errors: Vec<String> = system.with_world(&mut world, |rhai| {
        [
            r#"raycast(0, 0, 0, 1, 0, 0, 50, "wal")"#,
            r#"sphere_cast(0, 0, 0, 1, 0, 0, 50, 0.5, "wal")"#,
            r#"overlap_sphere(5, 0, 0, 1, #{mask: "wal"})"#,
            r#"overlap_box(5, 0, 0, 1, 1, 1, ["glass", "wal"])"#,
            r#"raycast(0, 0, 0, 1, 0, 0, 50, #{mask: "wal"})"#,
        ]
        .iter()
        .map(|s| rhai.eval::<rhai::Dynamic>(s).unwrap_err().to_string())
        .collect()
    });
    for err in &errors {
        assert!(err.contains("`wal` is not a collision layer"), "{err}");
        assert!(err.contains("did you mean `wall`?"), "{err}");
    }
    let (found, others) = system.with_world(&mut world, |rhai| {
        let found: String = rhai
            .eval(r#"entity_name(sphere_cast(0, 0, 0, 1, 0, 0, 50, 0.5, #{mask: "wall"}).entity)"#)
            .unwrap();
        let others: Vec<String> = [
            "overlap_sphere(0, 0, 0, 1, #{ignroe: 3})",
            "overlap_sphere(0, 0, 0, -1)",
            r#"overlap_box(0, 0, 0, 1, 1, 1, #{ignore: "wall"})"#,
        ]
        .iter()
        .map(|s| rhai.eval::<rhai::Dynamic>(s).unwrap_err().to_string())
        .collect();
        (found, others)
    });
    assert_eq!(found, "wall");
    assert!(
        others[0].contains("`ignroe` is not a query option"),
        "{}",
        others[0]
    );
    assert!(others[1].contains("`radius` is a size"), "{}", others[1]);
    assert!(others[2].contains("`ignore` is an entity"), "{}", others[2]);
}

/// #2342: a capture's scene, entered through the package's builder as
/// `flint render --scripts` enters it, for a project that declares `rock`.
/// A ray whose mask names it meets nothing (no physics is stepped) and is no
/// error; a name the project doesn't declare still is, in play's words.
#[test]
fn in_a_capture_a_ray_may_name_the_projects_layers() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let mut resources = lent(PhysicsSystem::new());
    // The project as a game's manifest declares it
    let root = std::env::temp_dir().join(format!("flint-2342-{}", std::process::id()));
    std::fs::create_dir_all(&root).unwrap();
    std::fs::write(
        root.join("flint.toml"),
        "[project]\n[project.physics]\nlayers = [\"rock\"]\n",
    )
    .unwrap();
    let project = flint_core::project::Project::at(&root).unwrap();
    std::fs::remove_dir_all(&root).unwrap();
    assert_eq!(project.physics_layers, ["rock"]);
    let (tables, styles) = (
        toml::Table::new(),
        flint_render::stylize::StyleRegistry::empty(),
    );
    let capture = flint_package::Capture {
        moment: false,
        scripts: true,
    };
    let registry = flint_package::Registry::default();
    let built = super::subsystem::for_scene(&mut flint_package::SceneCtx {
        world: &mut world,
        scene_path: "capture.scene.toml",
        tables: &tables,
        project: &project,
        styles: &styles,
        post: None,
        script: &mut system,
        renderer: None,
        gpu: None,
        pads: None,
        capture: Some(&capture),
        packages: None,
        model_config: None,
        models: None,
        resources: &mut resources,
        preload_audio: false,
        registry: &registry,
    });
    assert!(built.is_some(), "every scene has the subsystem");
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let (got, err) = system.with_world(&mut world, |rhai| {
        let got: rhai::Array = rhai
            .eval(
                r#"[type_of(raycast(0, 0, 0, 1, 0, 0, 50, ["rock"])),
                    type_of(raycast(0, 0, 0, 1, 0, 0, 50, "rock")),
                    collision_layers()]"#,
            )
            .unwrap();
        let err = rhai
            .eval::<rhai::Dynamic>(r#"raycast(0, 0, 0, 1, 0, 0, 50, ["rok"])"#)
            .unwrap_err()
            .to_string();
        (got.iter().map(|v| v.to_string()).collect::<Vec<_>>(), err)
    });
    assert_eq!(got, ["()", "()", r#"["default", "rock"]"#]);
    assert!(err.contains("`rok` is not a collision layer"), "{err}");
    assert!(err.contains("did you mean `rock`?"), "{err}");
    assert!(system.drain_commands().is_empty());
}

/// With no physics lent (a capture), the queries only ask, so they answer
/// nothing, as `raycast` does.
#[test]
fn the_shape_queries_answer_nothing_with_no_physics() {
    let mut system = system(true);
    let mut world = FlintWorld::new();
    let resources = Resources::new();
    let (mut sm, mut store) = (GameStateMachine::new(), PersistentStore::new());
    let _scope = system.state_scope(&mut sm, &mut store, &resources);
    let got = answers(
        &mut system,
        &mut world,
        r#"[type_of(sphere_cast(0, 0, 0, 1, 0, 0, 9, 1)), overlap_sphere(0, 0, 0, 9, "x"),
            overlap_box(0, 0, 0, 1, 1, 1)]"#,
    );
    assert_eq!(got, ["()", "[]", "[]"]);
    assert!(system.drain_commands().is_empty());
}
