//! Procgen resolution order (#32), headless: a recording sink stands in for
//! the renderer and the specs live in a `MemorySource`, the way a bundle
//! brings them on the web.

use super::*;
use crate::player::recorder::{Event, Recorder};
use crate::{GenerationCost, Generator, OutputKind, ProcGenSpec, SeededRng};
use flint_core::vfs::{self, MemorySource};
use std::path::{Path, PathBuf};
use std::sync::Arc;

/// A registered generator that always fails, for errors past the registry check.
struct Broken;
impl Generator for Broken {
    fn type_name(&self) -> &str {
        "broken"
    }
    fn revision(&self) -> u32 {
        1
    }
    fn output_kind(&self) -> OutputKind {
        OutputKind::Mesh
    }
    fn generate(
        &self,
        _spec: &ProcGenSpec,
        _rng: &mut SeededRng,
    ) -> crate::Result<GeneratorOutput> {
        Err(crate::ProcGenError::InvalidParameter {
            name: "everything".into(),
            reason: "this generator is broken on purpose".into(),
        })
    }
    fn param_schema(&self) -> serde_json::Value {
        serde_json::json!({})
    }
    fn estimate_cost(&self, _spec: &ProcGenSpec) -> GenerationCost {
        GenerationCost {
            estimated_vertices: 0,
            estimated_triangles: 0,
            estimated_texture_bytes: 0,
            estimated_generation_ms: 0.0,
        }
    }
}

fn spec(name: &str, generator: &str) -> String {
    format!(
        "generator = \"{generator}\"\n[meta]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
         [seed]\nmode = \"fixed\"\nvalue = 42\n"
    )
}

const SCENE: &str = "game/levels/grove.scene.toml";

/// Specs under `game/specs/` (one directory up from the scene, as games keep them).
fn source(specs: &[(&str, &str)]) -> Arc<MemorySource> {
    let mut src = MemorySource::new();
    src.insert(SCENE, "[scene]\nname = \"grove\"\n");
    for (name, generator) in specs {
        src.insert(
            format!("game/specs/{name}.procgen.toml"),
            spec(name, generator),
        );
    }
    Arc::new(src)
}

fn resolver_for(src: &Arc<MemorySource>) -> ProcGenResolver {
    let mut resolver = ProcGenResolver::new();
    resolver.register_generator(Box::new(Broken));
    vfs::scoped(src.clone(), || discover(&mut resolver, SCENE));
    resolver
}

/// `discover_specs` in the project the scene is found in.
fn discover(resolver: &mut ProcGenResolver, scene: &str) {
    let project = flint_core::project::Project::for_scene(Path::new(scene));
    discover_specs(resolver, &project, scene);
}

/// A world of entities naming `model.asset`s, and one ground naming a texture.
/// Its asset fields are the engine's `material.texture`, as a scene's load
/// would give it (#1852: the textures asked for are what the schemas type).
fn world(models: &[&str], texture: Option<&str>) -> FlintWorld {
    let mut world = FlintWorld::new();
    let mut registry = flint_schema::SchemaRegistry::new();
    registry
        .load_component_string(
            r#"[component.material.fields]
texture = { type = "asset", kind = ["textures", "specs"] }
"#,
        )
        .unwrap();
    world.set_asset_fields(Arc::new(flint_schema::AssetFields::of(&registry)));
    for (i, asset) in models.iter().enumerate() {
        let id = world.spawn(format!("thing_{i}")).unwrap();
        let mut model = toml::map::Map::new();
        model.insert("asset".into(), toml::Value::String(asset.to_string()));
        world.set_component(id, comp::MODEL, model.into()).unwrap();
    }
    if let Some(tex) = texture {
        let id = world.spawn("ground").unwrap();
        let mut material = toml::map::Map::new();
        material.insert("texture".into(), toml::Value::String(tex.to_string()));
        world
            .set_component(id, comp::MATERIAL, material.into())
            .unwrap();
    }
    world
}

fn config() -> ModelLoadConfig {
    ModelLoadConfig::from_scene_path(SCENE)
}

fn outcomes(results: &[(AssetRequest, Outcome)]) -> Vec<(&str, &Outcome)> {
    results.iter().map(|(r, o)| (r.name.as_str(), o)).collect()
}

#[test]
fn the_scenes_own_spec_beats_the_games() {
    let mut src = MemorySource::new();
    src.insert("game/specs/a.procgen.toml", spec("shared", "mock"));
    src.insert("game/levels/specs/b.procgen.toml", spec("shared", "broken"));
    // The scene's own spec wins over the game-wide one of the same name,
    // whatever their files are called.
    let mut resolver = ProcGenResolver::new();
    resolver.register_generator(Box::new(Broken));
    vfs::scoped(Arc::new(src), || discover(&mut resolver, SCENE));
    assert!(resolver.check_generator("shared").is_ok());
    assert!(
        resolver.generate("shared").is_err(),
        "the broken one, from beside the scene"
    );
}

#[test]
fn a_scene_two_folders_deep_finds_the_projects_specs() {
    // Before the one resolver a spec was looked for beside the scene and
    // one level up, so a scene at levels/act1/cave/ saw none of the game's.
    let mut src = MemorySource::new();
    src.insert("game/flint.toml", "");
    src.insert("game/specs/oak.procgen.toml", spec("oak_tree", "mock"));
    src.insert("game/specs/props/crate.procgen.toml", spec("crate", "mock"));
    src.insert("game/models/rock.procgen.toml", spec("rock", "mock"));
    src.insert(
        "game/engine/specs/pebble.procgen.toml",
        spec("pebble", "mock"),
    );
    let mut resolver = ProcGenResolver::new();
    vfs::scoped(Arc::new(src), || {
        discover(&mut resolver, "game/levels/act1/cave/a.scene.toml")
    });
    for name in ["oak_tree", "crate", "rock", "pebble"] {
        assert!(resolver.has_spec(name), "{name}");
    }
}

#[test]
fn procgen_spec_resolves_a_model() {
    let src = source(&[("oak_tree", "mock")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["oak_tree", "oak_tree"], None);
    let mut sink = Recorder::default();

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    assert_eq!(requests.len(), 1, "two entities, one asset: {requests:?}");
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Immediate);

    assert_eq!(outcomes(&results), vec![("oak_tree", &Outcome::Generated)]);
    assert_eq!(sink.events, vec![Event::Mesh("oak_tree".into(), 24)]);
}

#[test]
fn catalog_beats_procgen() {
    let src = source(&[("oak_tree", "mock")]);
    let resolver = resolver_for(&src);
    let world = world(&["oak_tree"], Some("oak_tree"));
    let mut config = config();
    config
        .overrides
        .insert("oak_tree".into(), PathBuf::from("store/ab/cd.glb"));

    let requests = collect_requests(&world, &config, &resolver, &Recorder::default());
    assert!(requests.is_empty(), "the catalog entry wins: {requests:?}");
}

#[test]
fn no_spec_leaves_the_name_to_the_file_loader() {
    let src = source(&[("oak_tree", "mock")]);
    let resolver = resolver_for(&src);
    let world = world(&["birch"], Some("bark"));
    let sink = Recorder::default().with_file("birch", AssetKind::Model);

    assert!(collect_requests(&world, &config(), &resolver, &sink).is_empty());
}

#[test]
fn an_uploaded_mesh_is_not_asked_for_again() {
    let src = source(&[("oak_tree", "mock")]);
    let resolver = resolver_for(&src);
    let world = world(&["oak_tree"], None);
    let mut sink = Recorder::default();
    sink.meshes.insert("oak_tree".into(), 24);

    assert!(collect_requests(&world, &config(), &resolver, &sink).is_empty());
}

#[test]
fn reload_is_a_cache_hit() {
    let src = source(&[("oak_tree", "mock")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["oak_tree"], None);

    // Two scene loads with one resolver: the player keeps it across transitions.
    for expected in [Outcome::Generated, Outcome::CacheHit] {
        let mut sink = Recorder::default(); // a fresh renderer each load
        let requests = collect_requests(&world, &config(), &resolver, &sink);
        let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Immediate);
        assert_eq!(outcomes(&results), vec![("oak_tree", &expected)]);
        assert_eq!(sink.events, vec![Event::Mesh("oak_tree".into(), 24)]);
    }
    let stats = resolver.cache_stats();
    assert_eq!((stats.hits, stats.misses), (1, 1), "generated once");
}

#[test]
fn deferred_shows_a_placeholder_then_swaps_it() {
    let src = source(&[("oak_tree", "mock")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["oak_tree"], None);
    let mut sink = Recorder::default();

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Deferred);
    assert_eq!(outcomes(&results), vec![("oak_tree", &Outcome::Deferred)]);
    // Immediately: the placeholder, and nothing generated yet.
    assert_eq!(
        sink.events,
        vec![Event::Placeholder("oak_tree".into(), AssetKind::Model)]
    );
    assert_eq!(resolver.cache_stats().misses, 0);
    assert!(resolver.is_pending("oak_tree"));

    // A frame later the queue finishes it, and it goes in over the placeholder.
    let completed = resolver.process_frame([0.0; 3]);
    apply_completed(&completed, &mut sink);
    apply_failures(&resolver.take_failures(), &mut sink);
    assert_eq!(
        sink.events,
        vec![
            Event::Placeholder("oak_tree".into(), AssetKind::Model),
            Event::Mesh("oak_tree".into(), 24),
        ]
    );
    assert!(!resolver.is_pending("oak_tree"));
}

#[test]
fn deferred_with_a_warm_cache_skips_the_placeholder() {
    let src = source(&[("oak_tree", "mock")]);
    let mut resolver = resolver_for(&src);
    resolver.generate("oak_tree").unwrap();
    let world = world(&["oak_tree"], None);
    let mut sink = Recorder::default();

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Deferred);
    assert_eq!(outcomes(&results), vec![("oak_tree", &Outcome::CacheHit)]);
    assert_eq!(sink.events, vec![Event::Mesh("oak_tree".into(), 24)]);
}

#[test]
fn unknown_generator_falls_back_to_the_file() {
    let src = source(&[("rock", "boulder_v9")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["rock"], None);
    let mut sink = Recorder::default().with_file("rock", AssetKind::Model);

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Immediate);
    let [(_, Outcome::FileFallback(reason))] = results.as_slice() else {
        panic!("{results:?}");
    };
    assert!(reason.contains("boulder_v9"), "{reason}");
    assert!(
        sink.events.is_empty(),
        "the file loader does it: {:?}",
        sink.events
    );
}

#[test]
fn unknown_generator_and_no_file_is_a_placeholder() {
    let src = source(&[("rock", "boulder_v9")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["rock"], Some("rock"));
    let mut sink = Recorder::default();

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    // Deferred or not: a missing generator is known at once, so it isn't queued.
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Deferred);
    assert!(results
        .iter()
        .all(|(_, o)| matches!(o, Outcome::Placeholder(_))));
    // Entities come in no fixed order; compare as a set.
    let mut events = sink.events.clone();
    events.sort_by_key(|e| format!("{e:?}"));
    assert_eq!(
        events,
        vec![
            Event::Placeholder("rock".into(), AssetKind::Model),
            Event::Placeholder("rock".into(), AssetKind::Texture),
        ]
    );
    assert_eq!(resolver.queue_stats().pending_count, 0);
}

#[test]
fn a_generator_error_falls_through() {
    let src = source(&[("rock", "broken")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["rock"], None);

    let mut with_file = Recorder::default().with_file("rock", AssetKind::Model);
    let requests = collect_requests(&world, &config(), &resolver, &with_file);
    let results = resolve(
        &requests,
        &mut resolver,
        &mut with_file,
        ProcGenMode::Immediate,
    );
    assert!(
        matches!(results[0].1, Outcome::FileFallback(_)),
        "{results:?}"
    );

    let mut without = Recorder::default();
    let results = resolve(
        &requests,
        &mut resolver,
        &mut without,
        ProcGenMode::Immediate,
    );
    assert!(
        matches!(results[0].1, Outcome::Placeholder(_)),
        "{results:?}"
    );
    assert_eq!(
        without.events,
        vec![Event::Placeholder("rock".into(), AssetKind::Model)]
    );
}

#[test]
fn a_queued_failure_loads_the_file_over_the_placeholder() {
    let src = source(&[("rock", "broken"), ("moss", "broken")]);
    let mut resolver = resolver_for(&src);
    let world = world(&["rock", "moss"], None);
    let mut sink = Recorder::default().with_file("rock", AssetKind::Model);

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Deferred);
    // Drain the queue: each failure is reported once, not dropped.
    let mut failures = Vec::new();
    for _ in 0..4 {
        assert!(resolver.process_frame([0.0; 3]).is_empty());
        failures.extend(resolver.take_failures());
    }
    assert_eq!(failures.len(), 2, "{failures:?}");
    apply_failures(&failures, &mut sink);

    let rock_file = Event::File("rock".into(), AssetKind::Model);
    assert!(sink.events.contains(&rock_file), "{:?}", sink.events);
    // moss has no file: its placeholder is all there is, and stays.
    assert!(!sink
        .events
        .iter()
        .any(|e| matches!(e, Event::File(n, _) | Event::Mesh(n, _) if n == "moss")));
}

#[test]
fn a_mesh_named_as_a_texture_is_refused() {
    let src = source(&[("oak_tree", "mock")]);
    let mut resolver = resolver_for(&src);
    let world = world(&[], Some("oak_tree"));
    let mut sink = Recorder::default();

    let requests = collect_requests(&world, &config(), &resolver, &sink);
    let results = resolve(&requests, &mut resolver, &mut sink, ProcGenMode::Immediate);
    let [(_, Outcome::Placeholder(reason))] = results.as_slice() else {
        panic!("{results:?}");
    };
    assert_eq!(reason, "a mesh can't be drawn as a texture");
}

/// With no `living_prop` to move it, a living spec in a scene is a still tree.
#[test]
fn a_skinned_mesh_draws_holding_still() {
    let mesh = crate::SkinnedMeshData {
        vertices: Vec::new(),
        indices: Vec::new(),
        materials: Vec::new(),
        submeshes: Vec::new(),
        bounding_box: crate::BoundingBox::from_positions(&[]),
        skeleton: crate::SkeletonDef { bones: Vec::new() },
    };
    let mut sink = Recorder::default();
    upload_output(
        "oak",
        AssetKind::Model,
        &GeneratorOutput::SkinnedMesh(mesh.clone()),
        &mut sink,
    )
    .unwrap();
    assert!(sink.meshes.contains_key("oak"));

    let refused = upload_output(
        "oak",
        AssetKind::Texture,
        &GeneratorOutput::SkinnedMesh(mesh),
        &mut sink,
    );
    assert_eq!(
        refused.unwrap_err(),
        "a skinned mesh can't be drawn as a texture"
    );
}

#[test]
fn image_sets_name_their_maps() {
    assert_eq!(image_set_name("brick", 0, ChannelSemantics::Color), "brick");
    assert_eq!(
        image_set_name("brick", 1, ChannelSemantics::Normal),
        "brick_normal"
    );
    assert_eq!(
        image_set_name("brick", 2, ChannelSemantics::Roughness),
        "brick_roughness"
    );
}

/// #1769: with no renderer only what a `mesh` or `convex` collider takes its
/// triangles from is asked for: its `collider.model`, else its entity's
/// `model.asset`, as physics reads them. A box collider's model, a runtime
/// model, a name with no spec and one already made are left alone, and a
/// name two colliders share is made once.
#[test]
fn a_scene_nobody_draws_asks_only_for_its_colliders_triangles() {
    let src = source(&[
        ("rock", "mock"),
        ("hull", "mock"),
        ("crate", "mock"),
        ("made", "mock"),
    ]);
    let mut resolver = resolver_for(&src);
    let mut world = FlintWorld::new();
    let thing = |world: &mut FlintWorld, name: &str, model: &str, collider: &str| {
        let id = world.spawn(name).unwrap();
        let model: toml::Value = toml::from_str(model).unwrap();
        world.set_component(id, comp::MODEL, model).unwrap();
        let collider: toml::Value = toml::from_str(collider).unwrap();
        world.set_component(id, COLLIDER, collider).unwrap();
    };
    thing(
        &mut world,
        "boulder",
        "asset = \"rock\"",
        "shape = \"mesh\"",
    );
    thing(
        &mut world,
        "pebble",
        "asset = \"rock\"",
        "shape = \"convex\"",
    );
    let hull = "shape = \"convex\"\nmodel = \"hull\"";
    thing(&mut world, "tree", "asset = \"birch\"", hull);
    thing(&mut world, "box", "asset = \"crate\"", "shape = \"box\"");
    let runtime = "asset = \"crate\"\nruntime = true";
    thing(&mut world, "upload", runtime, "shape = \"mesh\"");
    thing(&mut world, "file", "asset = \"birch\"", "shape = \"mesh\"");
    thing(&mut world, "again", "asset = \"made\"", "shape = \"mesh\"");
    let mut made = flint_package::surfaces::MadeTriangles::default();
    let one = (vec![[0.0; 3]; 3], vec![[0, 1, 2]]);
    flint_package::assets::MadeMeshes::made(&mut made, "made", one.0, one.1);

    let config = config();
    let names = |ids: Option<&[EntityId]>, made: &flint_package::surfaces::MadeTriangles| {
        collider_requests(&world, ids, &config, &resolver, made)
            .into_iter()
            .map(|r| r.name)
            .collect::<Vec<_>>()
    };
    assert_eq!(names(None, &made), ["rock", "hull"]);
    // A spawn's alone (#1107's late models)
    let tree = world.get_id("tree").unwrap();
    assert_eq!(names(Some(&[tree]), &made), ["hull"]);

    // Made, each is the generator's triangles, and nothing is uploaded
    let requests = collider_requests(&world, None, &config, &resolver, &made);
    let mut sink = TrianglesOnly { config: &config };
    let mut recording = Recording {
        sink: &mut sink,
        colliders: &mut made,
    };
    let results = resolve(
        &requests,
        &mut resolver,
        &mut recording,
        ProcGenMode::Immediate,
    );
    assert!(
        results.iter().all(|(_, o)| *o == Outcome::Generated),
        "{results:?}"
    );
    for name in ["rock", "hull"] {
        let triangles = made.get(name).unwrap().triangles.len();
        assert_eq!(triangles, 12, "{name}: the mock cube");
    }
}

/// An entity whose `collider` of `shape` names `model`, drawing nothing.
fn collider_world(shape: &str, model: &str) -> FlintWorld {
    let mut world = FlintWorld::new();
    let id = world.spawn("ledge").unwrap();
    let mut collider = toml::map::Map::new();
    collider.insert("shape".into(), toml::Value::String(shape.into()));
    collider.insert("model".into(), toml::Value::String(model.into()));
    world.set_component(id, COLLIDER, collider.into()).unwrap();
    world
}

#[test]
fn a_spec_only_a_mesh_collider_names_is_made_for_its_triangles() {
    // #1768: nothing draws `ledge_collider`, but a `mesh` or `convex`
    // collider takes its triangles; made, they reach the colliders
    let src = source(&[("ledge_collider", "mock")]);
    for shape in ["mesh", "convex"] {
        let mut resolver = resolver_for(&src);
        let world = collider_world(shape, "ledge_collider");
        let mut sink = Recorder::default();
        let requests = collect_requests(&world, &config(), &resolver, &sink);
        assert_eq!(
            requests.iter().map(|r| r.name.as_str()).collect::<Vec<_>>(),
            ["ledge_collider"],
            "{shape}"
        );
        let mut made = flint_package::surfaces::MadeTriangles::default();
        let mut recording = Recording {
            sink: &mut sink,
            colliders: &mut made,
        };
        let results = resolve(
            &requests,
            &mut resolver,
            &mut recording,
            ProcGenMode::Immediate,
        );
        assert_eq!(
            outcomes(&results),
            vec![("ledge_collider", &Outcome::Generated)]
        );
        let kept = made.get("ledge_collider").expect("its triangles are kept");
        assert_eq!(kept.triangles.len(), 12, "the mock's cube");
    }
}

#[test]
fn a_box_colliders_model_is_not_made() {
    // Only a `mesh` or `convex` collider reads its `model`
    let src = source(&[("ledge_collider", "mock")]);
    let resolver = resolver_for(&src);
    let world = collider_world("box", "ledge_collider");
    assert!(collect_requests(&world, &config(), &resolver, &Recorder::default()).is_empty());
}
