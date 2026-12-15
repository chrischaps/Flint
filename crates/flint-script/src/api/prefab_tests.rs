//! The `prefab` module from a script (#2347): a template spawned into the
//! running world, its scripts taken up the next update, its names counted,
//! and a despawned instance's scripts forgotten.

use crate::context::ScriptCommand;
use crate::ScriptSystem;
use flint_core::components as comp;
use flint_core::project::Project;
use flint_core::vfs;
use flint_ecs::FlintWorld;
use flint_runtime::RuntimeSystem;
use std::path::Path;
use std::sync::Arc;

const SCENE: &str = "game/scenes/a.scene.toml";

const BOLT: &str = r#"
[prefab]
name = "bolt"

[entities.body]
archetype = "shot"

[entities.body.script]
source = "bolt.rhai"

[entities.body.transform]
position = [0, 9, 0]

[entities.flame]
parent = "body"

[entities.flame.transform]
position = [0, 0, -1]
"#;

/// Counts its own calls into a `probe` component.
const BOLT_SCRIPT: &str = r#"
fn on_init() { set_field(self_entity(), "probe", "inits", 1.0); }
fn on_update() {
    let me = self_entity();
    let n = get_field(me, "probe", "updates") ?? 0.0;
    set_field(me, "probe", "updates", n + 1.0);
}
"#;

/// A project in memory, a world with one `spawner` entity running
/// `spawner`, and `frames` updates of it; what `check` makes of them.
fn run(spawner: &str, frames: usize, check: impl FnOnce(&mut ScriptSystem, &mut FlintWorld)) {
    let mut files = vfs::MemorySource::new();
    files.insert("game/flint.toml", "");
    files.insert(SCENE, "[scene]\nname = \"a\"\n");
    files.insert("game/prefabs/bolt.prefab.toml", BOLT);
    files.insert("game/scripts/bolt.rhai", BOLT_SCRIPT);
    files.insert("game/scripts/spawner.rhai", spawner);
    vfs::scoped(Arc::new(files), || {
        let mut registry = flint_schema::SchemaRegistry::new();
        registry
            .load_archetype_string(
                "[archetype.shot]\ncomponents = [\"collider\"]\n\n\
                 [archetype.shot.defaults.collider]\nradius = 0.2\n",
            )
            .unwrap();
        let mut world = FlintWorld::new();
        let id = world.spawn("spawner").unwrap();
        let mut script = toml::Table::new();
        script.insert("source".into(), "spawner.rhai".into());
        world
            .set_component(id, comp::SCRIPT, toml::Value::Table(script))
            .unwrap();

        let project = Project::for_scene(Path::new(SCENE));
        let mut system = ScriptSystem::new();
        system.load_scripts_from_scene(SCENE, &project);
        system.set_current_scene(SCENE, &project);
        system.set_schemas(Arc::new(registry));
        system.initialize(&mut world).unwrap();
        for _ in 0..frames {
            system.update(&mut world, 1.0 / 60.0).unwrap();
        }
        check(&mut system, &mut world);
    });
}

fn probe(world: &FlintWorld, name: &str, field: &str) -> Option<f64> {
    let id = world.get_id(name)?;
    world
        .get_components(id)?
        .get_field("probe", field)?
        .as_float()
}

#[test]
fn a_spawned_prefabs_script_runs_on_init_and_on_update() {
    // One bolt a frame, three in all
    let spawner = r#"
fn on_update() {
    let me = self_entity();
    let n = get_field(me, "probe", "fired") ?? 0;
    if n < 3 {
        spawn_prefab("bolt", n * 2.0, 0.0, 0.0);
        set_field(me, "probe", "fired", n + 1);
    }
}
"#;
    run(spawner, 4, |system, world| {
        assert!(
            system.errors().is_empty(),
            "{:?}",
            system.errors().summary()
        );
        for name in ["bolt#1", "bolt#2", "bolt#3"] {
            assert!(world.contains_name(name), "{name}");
            assert_eq!(probe(world, name, "inits"), Some(1.0), "{name}");
        }
        // Spawned in frame 1, it runs from frame 2: on_init then on_update
        assert_eq!(probe(world, "bolt#1", "updates"), Some(3.0));
        assert_eq!(probe(world, "bolt#3", "updates"), Some(1.0));
        let bolt = world.get_id("bolt#2").unwrap();
        let flame = world.get_id("bolt#2_flame").unwrap();
        assert_eq!(world.get_parent(flame), Some(bolt));
        let at = world.get_world_position(flame).unwrap();
        assert_eq!([at.x, at.y, at.z], [2.0, 0.0, -1.0]);
        // The archetype's defaults, from the schemas the host handed over
        let collider = world.get_component(bolt, "collider").unwrap();
        assert_eq!(collider["radius"].as_float(), Some(0.2));
    });
}

#[test]
fn a_despawned_instances_script_is_called_no_more_and_forgotten() {
    let spawner = r#"
fn on_update() {
    let me = self_entity();
    let frame = get_field(me, "probe", "frame") ?? 0;
    set_field(me, "probe", "frame", frame + 1);
    if frame == 0 { spawn_prefab("bolt"); }
    if frame == 3 { despawn_entity(get_entity("bolt#1")); }
}
"#;
    run(spawner, 3, |system, world| {
        assert_eq!(system.engine.scripts.len(), 2);
        assert_eq!(probe(world, "bolt#1", "updates"), Some(2.0));
        system.update(world, 1.0 / 60.0).unwrap();
        assert!(!world.contains_name("bolt#1"));
        system.update(world, 1.0 / 60.0).unwrap();
        assert_eq!(system.engine.scripts.len(), 1, "only the spawner's is left");
        assert!(
            system.errors().is_empty(),
            "{:?}",
            system.errors().summary()
        );
    });
}

#[test]
fn opts_place_name_and_parent_the_root() {
    let spawner = r#"
fn on_update() {
    let me = self_entity();
    if get_field(me, "probe", "done") != () { return; }
    set_field(me, "probe", "done", 1);
    let a = spawn_prefab("bolt", #{ name: "lead", position: [1, 2, 3], rotation: [0, 90, 0], scale: 2, parent: me });
    set_field(me, "probe", "lead", a);
    // A name that is taken spawns nothing
    set_field(me, "probe", "again", spawn_prefab("bolt", #{ name: "lead" }));
    // An unknown key is passed over with a warning
    spawn_prefab("bolt", #{ colour: "red" });
}
"#;
    run(spawner, 1, |system, world| {
        assert!(
            system.errors().is_empty(),
            "{:?}",
            system.errors().summary()
        );
        let spawner = world.get_id("spawner").unwrap();
        let lead = world.get_id("lead").unwrap();
        let probe_int = |field: &str| {
            world
                .get_components(spawner)
                .unwrap()
                .get_field("probe", field)
                .unwrap()
                .as_integer()
                .unwrap()
        };
        assert_eq!(probe_int("lead"), lead.raw() as i64);
        assert_eq!(probe_int("again"), -1);
        assert_eq!(world.get_parent(lead), Some(spawner));
        let t = world.get_component(lead, "transform").unwrap();
        assert_eq!(t["position"][2].as_float(), Some(3.0));
        assert_eq!(t["rotation"][1].as_float(), Some(90.0));
        assert_eq!(t["scale"][0].as_float(), Some(2.0));
        assert!(world.contains_name("bolt#1"), "the unnamed one");
    });
}

#[test]
fn a_missing_prefab_is_a_script_error_naming_where_it_looked() {
    let spawner = "fn on_update() { spawn_prefab(\"cannon\"); }";
    run(spawner, 1, |system, _| {
        let errors = system.errors().summary().join("\n");
        assert!(errors.contains("spawn_prefab"), "{errors}");
        assert!(errors.contains("prefabs/cannon.prefab.toml"), "{errors}");
    });
}

#[test]
fn preload_reads_the_template_and_asks_the_host_for_its_models() {
    let spawner = "fn on_init() { preload_prefab(\"bolt\"); }";
    run(spawner, 0, |system, _| {
        let commands = system.drain_commands();
        let preload = commands.iter().find_map(|c| match c {
            ScriptCommand::PreloadPrefab { name, prefab } => Some((name, prefab)),
            _ => None,
        });
        let (name, prefab) = preload.expect("a PreloadPrefab command");
        assert_eq!(name, "bolt");
        assert_eq!(prefab.entities.len(), 2);
        let held = crate::lock_or_recover(&system.engine.ctx).prefabs.held();
        assert_eq!(held, 1, "read once, held for the scene");
    });
}
