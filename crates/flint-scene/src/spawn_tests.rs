use super::*;
use flint_core::toml_util::toml_vec3;

/// A bolt: a body at the top with a flame under it, and a script. One
/// entity at the top, so it is the root.
const BOLT: &str = r#"
[prefab]
name = "bolt"

[entities.body]
archetype = "shot"

[entities.body.transform]
position = [1, 2, 3]
rotation_quat = [0, 0, 0, 1]

[entities.body.script]
source = "bolt.rhai"
note = "${PREFIX}_flame"

[entities.flame]
parent = "body"

[entities.flame.transform]
position = [0, 0, -1]
"#;

/// Two entities at the top: the instance gets a root of its own.
const PAIR: &str = r#"
[prefab]
name = "pair"

[entities.left.transform]
position = [-1, 0, 0]

[entities.right.transform]
position = [1, 0, 0]

[entities.tip]
parent = "right"
"#;

fn prefab(text: &str) -> PrefabFile {
    toml::from_str(text).unwrap()
}

fn registry() -> SchemaRegistry {
    let mut registry = SchemaRegistry::new();
    registry
        .load_component_string(
            "[component.transform]\n[component.transform.fields]\n\
             position = { type = \"vec3\", default = [0, 0, 0] }\n\
             scale = { type = \"vec3\", default = [1, 1, 1] }\n",
        )
        .unwrap();
    registry
        .load_component_string(
            "[component.collider]\n[component.collider.fields]\n\
             shape = { type = \"string\", default = \"sphere\" }\n\
             radius = { type = \"f32\", default = 0.5 }\n",
        )
        .unwrap();
    registry
        .load_archetype_string(
            "[archetype.shot]\ncomponents = [\"collider\"]\n\n\
             [archetype.shot.defaults.collider]\nradius = 0.2\n",
        )
        .unwrap();
    registry
}

fn world_with(names: &[&str]) -> FlintWorld {
    let mut world = FlintWorld::new();
    for name in names {
        world.spawn(*name).unwrap();
    }
    world
}

fn position(world: &FlintWorld, id: EntityId) -> [f32; 3] {
    let p: [f32; 3] =
        toml_vec3(&world.get_component(id, "transform").unwrap()["position"]).unwrap();
    p
}

#[test]
fn a_lone_top_entity_is_the_root_and_takes_the_instances_name() {
    let mut world = world_with(&["ground", "sky"]);
    let spawned = spawn_prefab(
        &mut world,
        &prefab(BOLT),
        "bolt#1",
        &Placement::default(),
        &registry(),
    )
    .unwrap();
    // Ids follow the scene's, root first
    assert_eq!(spawned.root, EntityId::from_raw(3));
    assert_eq!(
        spawned.entities,
        vec![EntityId::from_raw(3), EntityId::from_raw(4)]
    );
    assert_eq!(world.get_id("bolt#1"), Some(spawned.root));
    let flame = world.get_id("bolt#1_flame").unwrap();
    assert_eq!(world.get_parent(flame), Some(spawned.root));
    // ${PREFIX} is the instance's name
    let script = world.get_component(spawned.root, "script").unwrap();
    assert_eq!(script["note"].as_str(), Some("bolt#1_flame"));
    // The template's own place stands without a placement
    assert_eq!(position(&world, spawned.root), [1.0, 2.0, 3.0]);
}

#[test]
fn each_entity_is_what_a_scene_load_makes_of_it() {
    let registry = registry();
    let mut world = FlintWorld::new();
    let spawned = spawn_prefab(
        &mut world,
        &prefab(BOLT),
        "b",
        &Placement::default(),
        &registry,
    )
    .unwrap();
    // The same template as a scene's [prefabs] instance would expand it
    let scene = r#"
[scene]
name = "s"

[entities.b]
archetype = "shot"

[entities.b.transform]
position = [1, 2, 3]
rotation_quat = [0, 0, 0, 1]

[entities.b.script]
source = "bolt.rhai"
note = "b_flame"

[entities.b_flame]
parent = "b"

[entities.b_flame.transform]
position = [0, 0, -1]
"#;
    let (loaded, _) = crate::load_scene_string(scene, &registry).unwrap();
    for name in ["b", "b_flame"] {
        let ours = world.get_components(world.get_id(name).unwrap()).unwrap();
        let theirs = loaded.get_components(loaded.get_id(name).unwrap()).unwrap();
        assert_eq!(ours.archetype, theirs.archetype, "{name}");
        assert_eq!(ours.component_names(), theirs.component_names(), "{name}");
        for component in ours.component_names() {
            assert_eq!(
                ours.get(component),
                theirs.get(component),
                "{name}.{component}"
            );
        }
    }
    let collider = world.get_component(spawned.root, "collider").unwrap();
    assert_eq!(collider["radius"].as_float(), Some(0.2));
}

#[test]
fn several_top_entities_hang_under_a_root_of_the_instances_own() {
    let mut world = FlintWorld::new();
    let spawned = spawn_prefab(
        &mut world,
        &prefab(PAIR),
        "pair#2",
        &Placement {
            position: Some([10.0, 0.0, 0.0]),
            ..Placement::default()
        },
        &registry(),
    )
    .unwrap();
    assert_eq!(world.get_name(spawned.root), Some("pair#2"));
    assert_eq!(spawned.entities.len(), 4);
    let left = world.get_id("pair#2_left").unwrap();
    let right = world.get_id("pair#2_right").unwrap();
    let tip = world.get_id("pair#2_tip").unwrap();
    assert_eq!(world.get_parent(left), Some(spawned.root));
    assert_eq!(world.get_parent(right), Some(spawned.root));
    assert_eq!(world.get_parent(tip), Some(right));
    // The children keep their places, under the root's
    assert_eq!(position(&world, left), [-1.0, 0.0, 0.0]);
    let at = world.get_world_position(left).unwrap();
    assert_eq!([at.x, at.y, at.z], [9.0, 0.0, 0.0]);
}

#[test]
fn a_placement_moves_turns_scales_and_parents_the_root() {
    let mut world = world_with(&["ship"]);
    let ship = world.get_id("ship").unwrap();
    let spawned = spawn_prefab(
        &mut world,
        &prefab(BOLT),
        "b",
        &Placement {
            position: Some([5.0, 6.0, 7.0]),
            rotation: Some([0.0, 90.0, 0.0]),
            scale: Some([2.0, 2.0, 2.0]),
            parent: Some(ship),
            ..Placement::default()
        },
        &registry(),
    )
    .unwrap();
    let transform = world.get_component(spawned.root, "transform").unwrap();
    assert_eq!(position(&world, spawned.root), [5.0, 6.0, 7.0]);
    assert_eq!(transform["rotation"][1].as_float(), Some(90.0));
    // The template's quaternion would win over the rotation asked for
    assert!(transform.get("rotation_quat").is_none());
    assert_eq!(transform["scale"][0].as_float(), Some(2.0));
    assert_eq!(world.get_parent(spawned.root), Some(ship));

    let turned = spawn_prefab(
        &mut world,
        &prefab(BOLT),
        "c",
        &Placement {
            rotation_quat: Some([0.0, 0.6, 0.0, 0.8]),
            ..Placement::default()
        },
        &registry(),
    )
    .unwrap();
    let transform = world.get_component(turned.root, "transform").unwrap();
    assert_eq!(transform["rotation_quat"][1].as_float(), Some(0.6));
}

#[test]
fn a_taken_name_spawns_nothing() {
    let mut world = world_with(&["b_flame"]);
    let before = world.entity_count();
    let err = spawn_prefab(
        &mut world,
        &prefab(BOLT),
        "b",
        &Placement::default(),
        &registry(),
    )
    .unwrap_err();
    assert!(
        err.to_string().contains("'b_flame' already exists"),
        "{err}"
    );
    assert_eq!(world.entity_count(), before);
    assert!(!world.contains_name("b"));
}

#[test]
fn a_parent_the_prefab_lacks_is_refused() {
    let bad = "[prefab]\nname = \"bad\"\n\n[entities.a]\nparent = \"nobody\"\n";
    let err = instance_entities(&prefab(bad), "x").unwrap_err();
    assert!(err.to_string().contains("'nobody'"), "{err}");
}

#[test]
fn a_despawned_instance_takes_all_of_itself() {
    let mut world = FlintWorld::new();
    let spawned = spawn_prefab(
        &mut world,
        &prefab(PAIR),
        "p",
        &Placement::default(),
        &registry(),
    )
    .unwrap();
    let removed = world.despawn(spawned.root).unwrap();
    assert_eq!(removed.len(), 4);
    assert_eq!(world.entity_count(), 0);
}
