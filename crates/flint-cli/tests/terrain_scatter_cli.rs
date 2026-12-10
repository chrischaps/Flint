//! A terrain recipe's `[[scatter]]` in a playtest (#1825): the trees are
//! where the recipe puts them, the same every run, and their trunks stop a
//! ball. The recipe is the terrain package's golden `terrain-forest`
//! (`packages/terrain/goldens/scenes/forest.terrain.toml`), copied into a
//! game with the pine beside it.

use flint_core::components as comp;
use flint_terrain::scatter::{place, Placement, Tested};
use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Where the scene puts the terrain's first corner.
const ORIGIN: [f32; 3] = [-80.0, 0.0, -80.0];

/// A game holding the golden's recipe (its pine named as a model the
/// search finds, `collider` as given) and a scene of that terrain, a ball
/// and a thrower.
fn game(name: &str, collider: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_scatter_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/scenes/models/pine.glb"),
        dir.join("models/pine.glb"),
    )
    .unwrap();
    let recipe =
        std::fs::read_to_string(repo().join("packages/terrain/goldens/scenes/forest.terrain.toml"))
            .unwrap()
            .replace("../../../../tests/fixtures/scenes/models/pine.glb", "pine")
            .replace("collider = { radius = 0.25, height = 5.0 }", collider);
    std::fs::write(dir.join("forest.terrain.toml"), recipe).unwrap();
    dir
}

/// The placements the bind makes of the game's recipe, by the bind's own
/// path: the terrain component made (`make_terrain`), then placed.
fn placements(dir: &Path) -> Vec<Placement> {
    let mut world = flint_ecs::FlintWorld::new();
    let id = world.spawn("mountain").unwrap();
    world
        .set_component(
            id,
            flint_terrain::components::TERRAIN,
            toml::from_str("spec = \"forest.terrain.toml\"").unwrap(),
        )
        .unwrap();
    let scene = dir.join("game.scene.toml");
    let project = flint_core::project::Project::for_scene(&scene);
    let made = flint_terrain::source::make_terrain(
        &world.view(id, flint_terrain::components::TERRAIN),
        &project,
        dir,
    )
    .expect("the recipe makes a terrain");
    let recipe = made.recipe.as_ref().unwrap();
    place(
        &recipe.source.spec,
        &Tested::bake(&recipe.maps),
        &made.heightmap,
        &made.config,
        recipe.seed,
    )
    .placements
}

/// A trunk to throw at: a tall pine with open, level ground for 4 m before
/// it and 8 m past it along +X, the ball's flight 2 m over its foot.
fn target(placed: &[Placement], ground: impl Fn(f32, f32) -> f32) -> &Placement {
    placed
        .iter()
        .filter(|p| p.scale > 1.0)
        .find(|p| {
            let [x, y, z] = p.position;
            let foot = ground(x, z);
            let level = (-8..=16).all(|i| {
                let gx = x + i as f32 * 0.5;
                (ground(gx, z) - foot).abs() < 1.2
            });
            // Nothing else of the rule in the lane before it
            let clear = placed.iter().all(|q| {
                q.name == p.name
                    || !(q.position[0] > x - 5.0
                        && q.position[0] < x + 9.0
                        && (q.position[2] - z).abs() < 1.5)
            });
            level && clear && y > 1.0
        })
        .expect("a pine with level, open ground beside it")
}

fn run(dir: &Path, scene: &str, input: &str) -> (Output, Value) {
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("game.input.txt"), input).unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args([
            "--json",
            "playtest",
            "game.scene.toml",
            "--input-script",
            "game.input.txt",
            "--schemas",
            &schemas,
            "--exit-after",
            "2.5",
        ])
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let d: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON document ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out, d)
}

/// The ball, the thrower and the tree's place as the game reads it.
const THROWER: &str = r#"
fn on_update() {
    let ball = get_entity("ball");
    if persist_get("thrown") != true {
        set_velocity(ball, 6.0, 0.0, 0.0);
        persist_set("thrown", true);
        let tree = get_entity(TREE);
        let p = get_position(tree);
        test_log("tree_x", p.x);
        test_log("tree_y", p.y);
        test_log("tree_z", p.z);
    }
    if total_time() >= 2.0 && persist_get("read") != true {
        test_log("ball_x", get_position(ball).x);
        persist_set("read", true);
    }
}
"#;

fn scene_for(tree: &str, ball: [f32; 3]) -> (String, String) {
    let scene = format!(
        "[scene]\nname = \"Pine Slope\"\n\n\
         [entities.mountain]\narchetype = \"terrain\"\n\
         [entities.mountain.transform]\nposition = [{}, {}, {}]\n\
         [entities.mountain.terrain]\nspec = \"forest.terrain.toml\"\n\n\
         [entities.ball]\n[entities.ball.transform]\nposition = [{}, {}, {}]\n\
         [entities.ball.rigidbody]\nbody_type = \"dynamic\"\ngravity_scale = 0.0\n\
         [entities.ball.collider]\nshape = \"sphere\"\nsize = [0.4, 0.4, 0.4]\n\n\
         [entities.thrower]\n[entities.thrower.script]\nsource = \"throw.rhai\"\n",
        ORIGIN[0], ORIGIN[1], ORIGIN[2], ball[0], ball[1], ball[2]
    );
    let script = THROWER.replace("TREE", &format!("\"{tree}\""));
    (scene, script)
}

/// `flint check` holds a scatter rule as it holds the rest of the recipe: a
/// key nothing reads is named with what was meant, and a model the search
/// finds neither as a file nor a spec is a `missing-asset` at the rule.
/// `flint gen --describe terrain_v1` lists the rule's keys.
#[test]
fn check_names_a_scatter_rules_unknown_key_and_missing_model() {
    let dir = game("check", "collider = false");
    let recipe = std::fs::read_to_string(dir.join("forest.terrain.toml"))
        .unwrap()
        .replace("spacing = 3.0", "spacnig = 3.0")
        + "\n[[scatter]]\nname = \"oaks\"\nmodel = \"oak\"\n";
    std::fs::write(dir.join("forest.terrain.toml"), recipe).unwrap();
    let (scene, _) = scene_for("x", [0.0; 3]);
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let out = Command::new(FLINT)
        .current_dir(&dir)
        .args(["--json", "check", "game.scene.toml", "--schemas", &schemas])
        .output()
        .unwrap();
    let d: Value = serde_json::from_slice(&out.stdout).unwrap();
    let found = |code: &str, field: &str| {
        d["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .find(|x| x["code"] == code && x["field"] == field)
            .cloned()
    };
    let typo = found("bad-terrain-spec", "scatter[0].spacnig").unwrap_or_else(|| panic!("{d:#}"));
    assert!(
        typo["message"].as_str().unwrap().contains("spacing"),
        "{typo:#}"
    );
    let oak = found("missing-asset", "scatter[1].model").unwrap_or_else(|| panic!("{d:#}"));
    assert_eq!(oak["severity"], "error", "{oak:#}");
    assert!(
        oak["message"].as_str().unwrap().contains("'oak'"),
        "{oak:#}"
    );
    // The pine is found, so it isn't named
    assert!(
        found("missing-asset", "scatter[0].model").is_none(),
        "{d:#}"
    );
    assert!(!out.status.success());

    let out = Command::new(FLINT)
        .args(["gen", "--describe", "terrain_v1"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    for key in [
        "scatter[].spacing",
        "scatter[].slope_max",
        "scatter[].layer",
        "scatter[].collider",
    ] {
        assert!(text.contains(key), "--describe lacks {key}:\n{text}");
    }
}

/// A streamed range's props past the load radius (#1979): a tile that isn't
/// in draws only its stand-in and its far trees' cards, and a rule with no
/// `impostor` gets the default one when its models are glTF files. One whose
/// model is a procgen spec's name has no file to bake a card of, so
/// `flint check` says its props draw only within `load_radius`, once for
/// the recipe however many tiles name it; the pine, a bare name the search
/// finds as `models/pine.glb`, isn't named. Not streamed, nothing is said.
#[test]
fn check_names_a_streamed_rule_that_cant_stand_past_the_load_radius() {
    let dir = game("streamed", "collider = false");
    let recipe = std::fs::read_to_string(dir.join("forest.terrain.toml")).unwrap()
        + "\n[[scatter]]\nname = \"boulders\"\nmodel = \"boulder\"\ndensity = 0.001\nspacing = 20.0\n";
    std::fs::write(dir.join("forest.terrain.toml"), recipe).unwrap();
    std::fs::create_dir_all(dir.join("specs")).unwrap();
    std::fs::write(
        dir.join("specs/boulder.procgen.toml"),
        "generator = \"rock_v1\"\n\n[meta]\nname = \"boulder\"\n",
    )
    .unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let check = |terrain: &str| -> Vec<Value> {
        let scene = format!(
            "[scene]\nname = \"Streamed Pines\"\n\n\
             [entities.east]\narchetype = \"terrain\"\n\
             [entities.east.terrain]\nspec = \"forest.terrain.toml\"\n{terrain}\n\n\
             [entities.west]\narchetype = \"terrain\"\n\
             [entities.west.transform]\nposition = [-200.0, 0.0, 0.0]\n\
             [entities.west.terrain]\nspec = \"forest.terrain.toml\"\n{terrain}\n"
        );
        std::fs::write(dir.join("streamed.scene.toml"), scene).unwrap();
        let out = Command::new(FLINT)
            .current_dir(&dir)
            .args([
                "--json",
                "check",
                "streamed.scene.toml",
                "--schemas",
                &schemas,
            ])
            .output()
            .unwrap();
        let d: Value = serde_json::from_slice(&out.stdout).unwrap();
        d["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| {
                x["code"] == "bad-terrain-spec"
                    && x["message"].as_str().unwrap().contains("load_radius")
            })
            .cloned()
            .collect()
    };
    let said = check("load_radius = 50.0");
    assert_eq!(said.len(), 1, "once for the recipe: {said:#?}");
    assert_eq!(said[0]["field"], "scatter[1]", "{said:#?}");
    assert_eq!(said[0]["severity"], "warning", "{said:#?}");
    assert!(
        said[0]["message"].as_str().unwrap().contains("'boulders'"),
        "{said:#?}"
    );
    assert!(check("").is_empty(), "a terrain that doesn't stream");
}

/// The done-when's two runs: a ball thrown at a trunk stops at its capsule,
/// and with `collider = false` the same throw flies on through the tree.
/// Each run reads the tree where the recipe placed it, and two runs of one
/// game read the same.
#[test]
fn a_ball_thrown_at_a_scattered_trunk_stops_at_its_capsule() {
    let solid = game("solid", "collider = { radius = 0.25, height = 5.0 }");
    let placed = placements(&solid);
    assert!(placed.len() > 300, "{} pines", placed.len());

    // The drawn ground, as the bind made it, for the lane
    let mut world = flint_ecs::FlintWorld::new();
    let id = world.spawn("mountain").unwrap();
    world
        .set_component(
            id,
            flint_terrain::components::TERRAIN,
            toml::from_str("spec = \"forest.terrain.toml\"").unwrap(),
        )
        .unwrap();
    let project = flint_core::project::Project::for_scene(&solid.join("game.scene.toml"));
    let made = flint_terrain::source::make_terrain(
        &world.view(id, flint_terrain::components::TERRAIN),
        &project,
        &solid,
    )
    .unwrap();
    let (w, d, s) = (
        made.config.width,
        made.config.depth,
        made.config.height_scale,
    );
    let ground = |x: f32, z: f32| made.heightmap.sample(x / w, z / d) * s;

    let tree = target(&placed, ground);
    let [tx, _, tz] = tree.position;
    let foot = ground(tx, tz);
    let world_x = ORIGIN[0] + tx;
    let ball = [world_x - 4.0, foot + 2.0, ORIGIN[2] + tz];
    let name = format!("mountain__{}", tree.name);
    let (scene, script) = scene_for(&name, ball);
    std::fs::write(solid.join("scripts/throw.rhai"), &script).unwrap();
    let input = "2.4 expect persist read == true\n";

    let (out, a) = run(&solid, &scene, input);
    assert!(out.status.success(), "{a:#}");
    let (_, b) = run(&solid, &scene, input);
    assert_eq!(
        a["log"], b["log"],
        "two loads read the tree and the ball apart"
    );

    // The tree is where the recipe put it, on the ground (`get_position`
    // reads its transform: the terrain's child, in the terrain's frame)
    let log = &a["log"];
    let read = |k: &str| log[k].as_f64().unwrap_or_else(|| panic!("{k}: {a:#}")) as f32;
    assert!((read("tree_x") - tx).abs() < 1e-3, "{a:#}");
    assert!((read("tree_z") - tz).abs() < 1e-3, "{a:#}");
    assert!((read("tree_y") - tree.position[1]).abs() < 1e-3, "{a:#}");

    // Stopped short of the trunk's axis by about the two radii
    let stopped = read("ball_x");
    let reach = 0.25 * tree.scale + 0.2;
    eprintln!("ball stopped at {stopped:.3}, the trunk's axis at {world_x:.3}, reach {reach:.3}");
    assert!(
        stopped < world_x - reach + 0.05,
        "the ball passed the trunk: {a:#}"
    );
    assert!(
        stopped > world_x - reach - 0.5,
        "the ball stopped before the trunk: {a:#}"
    );

    // The same throw with no trunk colliders flies on past
    let ghost = game("ghost", "collider = false");
    std::fs::write(ghost.join("scripts/throw.rhai"), &script).unwrap();
    let (out, g) = run(&ghost, &scene, input);
    assert!(out.status.success(), "{g:#}");
    let flew = g["log"]["ball_x"].as_f64().unwrap() as f32;
    assert!(
        flew > world_x + 4.0,
        "with no collider the ball stopped at {flew}: {g:#}"
    );
}

/// A game laid out as SkiMountain is (#1880): its scenes in `scenes/`, the
/// recipe in a folder of its own (`lib/forest/`) whose pine is written as a
/// file from the recipe's folder (`../trees/pine.glb`), which from the
/// scene's folder is nowhere. A second recipe names the pine bare (`pine`),
/// which the `models/pine.glb` beside the scenes answers.
fn apart() -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_scatter_cli")
        .join("apart");
    let _ = std::fs::remove_dir_all(&dir);
    for sub in ["scenes/models", "lib/forest", "lib/trees"] {
        std::fs::create_dir_all(dir.join(sub)).unwrap();
    }
    let pine = repo().join("tests/fixtures/scenes/models/pine.glb");
    std::fs::copy(&pine, dir.join("lib/trees/pine.glb")).unwrap();
    std::fs::copy(&pine, dir.join("scenes/models/pine.glb")).unwrap();
    let fixtures = repo()
        .join("tests/fixtures/")
        .to_string_lossy()
        .replace('\\', "/");
    let recipe =
        std::fs::read_to_string(repo().join("packages/terrain/goldens/scenes/forest.terrain.toml"))
            .unwrap()
            .replace(
                "../../../../tests/fixtures/scenes/models/pine.glb",
                "../trees/pine.glb",
            )
            .replace("../../../../tests/fixtures/", &fixtures)
            .replace(
                "collider = { radius = 0.25, height = 5.0 }",
                "collider = false",
            );
    std::fs::write(dir.join("lib/forest/forest.terrain.toml"), &recipe).unwrap();
    let bare = recipe.replace("\"../trees/pine.glb\"", "\"pine\"");
    std::fs::write(dir.join("lib/forest/bare.terrain.toml"), bare).unwrap();
    for (scene, spec) in [("run", "forest"), ("bare", "bare")] {
        std::fs::write(
            dir.join(format!("scenes/{scene}.scene.toml")),
            format!(
                "[scene]\nname = \"Apart\"\n\n\
                 [camera]\nposition = [0.0, 46.0, -104.0]\ntarget = [0.0, 18.0, 0.0]\n\n\
                 [entities.sun.light]\ntype = \"directional\"\ndirection = [0.35, 0.55, -0.75]\n\n\
                 [entities.mountain]\narchetype = \"terrain\"\n\
                 [entities.mountain.transform]\nposition = [-80, 0, -80]\n\
                 [entities.mountain.terrain]\nspec = \"lib/forest/{spec}.terrain.toml\"\n"
            ),
        )
        .unwrap();
    }
    dir
}

/// The trees [`apart`]'s recipe `spec` spawns from its scenes' folder, by
/// the bind's own path, each with its `model.asset` and the file the model
/// loader's search finds for it from that folder.
fn spawned_models(dir: &Path, spec: &str) -> Vec<(String, Option<PathBuf>)> {
    let scene_dir = dir.join("scenes");
    let mut world = flint_ecs::FlintWorld::new();
    let id = world.spawn("mountain").unwrap();
    world
        .set_component(
            id,
            flint_terrain::components::TERRAIN,
            toml::from_str(&format!("spec = \"lib/forest/{spec}.terrain.toml\"")).unwrap(),
        )
        .unwrap();
    let project = flint_core::project::Project::for_scene(&scene_dir.join("run.scene.toml"));
    let made = flint_terrain::source::make_terrain(
        &world.view(id, flint_terrain::components::TERRAIN),
        &project,
        &scene_dir,
    )
    .expect("the recipe is found from the scene");
    let report =
        flint_terrain::scatter::scatter_made(&mut world, id, "mountain", &made, &scene_dir, None)
            .expect("the recipe has a rule");
    report
        .spawned
        .ids
        .iter()
        .map(|&tree| {
            let asset = world.view(tree, comp::MODEL).str("asset", "").to_string();
            let found = project
                .resolve(flint_core::project::AssetKind::Models, &asset, &scene_dir)
                .ok();
            (asset, found)
        })
        .collect()
}

/// #1880's done-when: a recipe named from a scene in another folder draws
/// the pine it writes as a file from its own folder, as its layer textures
/// are found; a rule naming a bare model (`pine`) finds the scene's
/// `models/pine.glb` as before; `flint check` looks where the spawn looks
/// and names the recipe's folder when the file is gone; `--describe` says
/// so; and `flint render` of the scene from the game's root, as the issue
/// ran it, loads the pines and finds every model (skipped with no GPU).
#[test]
fn a_recipe_in_another_folder_draws_the_trees_its_own_paths_name() {
    let dir = apart();
    let trees = spawned_models(&dir, "forest");
    assert!(trees.len() > 300, "{} pines", trees.len());
    let beside = std::fs::canonicalize(dir.join("lib/trees/pine.glb")).unwrap();
    for (asset, found) in &trees {
        let found = found
            .as_deref()
            .unwrap_or_else(|| panic!("the loader finds no '{asset}'"));
        assert_eq!(
            std::fs::canonicalize(found).unwrap(),
            beside,
            "'{asset}' is not the recipe's pine"
        );
    }
    let bare = spawned_models(&dir, "bare");
    assert!(!bare.is_empty());
    for (asset, found) in &bare {
        assert_eq!(asset, "pine");
        let found = found.as_deref().expect("the scene's models/pine.glb");
        assert!(
            found.ends_with("scenes/models/pine.glb"),
            "{}",
            found.display()
        );
    }

    let check = || -> Value {
        let out = Command::new(FLINT)
            .current_dir(&dir)
            .args(["--json", "check", "scenes/run.scene.toml", "--schemas"])
            .arg(repo().join("schemas"))
            .output()
            .expect("run flint");
        serde_json::from_slice(&out.stdout)
            .unwrap_or_else(|e| panic!("{e}: {}", String::from_utf8_lossy(&out.stderr)))
    };
    let missing = |d: &Value| -> Vec<String> {
        d["diagnostics"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|x| x["code"] == "missing-asset")
            .map(|x| x.to_string().replace("\\\\", "/"))
            .collect()
    };
    let d = check();
    assert!(missing(&d).is_empty(), "{d:#}");
    let gone = dir.join("lib/trees/gone.glb");
    std::fs::rename(dir.join("lib/trees/pine.glb"), &gone).unwrap();
    let d = check();
    std::fs::rename(&gone, dir.join("lib/trees/pine.glb")).unwrap();
    let said = missing(&d);
    assert_eq!(said.len(), 1, "{d:#}");
    assert!(said[0].contains("scatter[0].model"), "{}", said[0]);
    assert!(
        said[0].contains("lib/forest/../trees/pine.glb"),
        "{}",
        said[0]
    );
    assert!(said[0].contains("the recipe's folder"), "{}", said[0]);

    let out = Command::new(FLINT)
        .args(["gen", "--describe", "terrain_v1"])
        .output()
        .unwrap();
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains("looked for from the recipe's folder"),
        "--describe doesn't say where a scatter model is looked for:\n{text}"
    );

    let out = Command::new(FLINT)
        .current_dir(&dir)
        .args(["render", "scenes/run.scene.toml", "--schemas"])
        .arg(repo().join("schemas"))
        .args([
            "--width",
            "160",
            "--height",
            "90",
            "--no-grid",
            "-o",
            "run.png",
        ])
        .args(["--load-report", "--report", "json"])
        .output()
        .expect("run flint");
    let stderr = String::from_utf8_lossy(&out.stderr);
    if !out.status.success() && stderr.contains("headless render context") {
        eprintln!("no GPU adapter: the render is skipped");
        return;
    }
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("not found"), "{stderr}");
    let report: Value = serde_json::from_slice(&out.stdout).unwrap();
    let models = report["load"]["stages"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["stage"] == "models")
        .and_then(|s| s["count"].as_u64())
        .unwrap_or(0);
    assert!(models > 0, "no model loaded: {:#}", report["load"]);
}

/// SkiMountain's test slope at a small size (#1985, SkiMountain#10): a
/// recipe whose own bake is flat and all layer 0, and whose one
/// `[[scatter]]` rule keeps to layer 3 (the forest strips) and to slopes
/// over 0.3 rise over run. The scene's terrain names a `heightmap` (flat
/// for the first 32 m, then a pitch at 0.5) and a `splat_map` (two forest
/// strips down the fall line, lanes between) in the bake's place.
const SLOPE_RECIPE: &str = r#"[meta]
name = "test_slope"
version = "1.0.0"

[seed]
mode = "fixed"
value = 3

[geometry]
width = 96.0
depth = 96.0
height_scale = 40.0
resolution = 65
chunk_resolution = 16

[[scatter]]
name = "forest_pines"
model = "pine"
density = 0.3
spacing = 2.5
layer = 3
layer_min = 0.9
slope_min = 0.3
collider = false
"#;

/// Each pine the rule planted, judged by the ground the skis read
/// (`terrain_surface`, `terrain_slope`), not by the scatter's own sums: a
/// pine off the forest layer, on ground under 12 degrees (the rule's 0.3 is
/// 16.7; the drawn normals blend across the break of slope) or on the flat
/// start is `bad`. World x of the strips: the terrain's corner is at -48.
const SLOPE_FOREST: &str = r#"
fn on_update() {
    let slope = get_entity("slope");
    let pines = 0;
    let west = 0;
    let east = 0;
    let bad = 0;
    let first_bad = "";
    for k in get_children(slope) {
        let n = entity_name(k);
        if !n.contains("__forest_pines_") { continue; }
        pines += 1;
        let p = get_world_position(k);
        let forest = terrain_surface(p.x, p.z).weights[3];
        let deg = terrain_slope(p.x, p.z);
        if p.x >= -32.0 && p.x < -16.0 { west += 1; }
        if p.x >= 16.0 && p.x < 32.0 { east += 1; }
        if forest < 0.85 || deg < 12.0 || p.z < -17.0 {
            bad += 1;
            if first_bad == "" {
                first_bad = `${n} at (${p.x}, ${p.z}): forest ${forest}, ${deg} degrees`;
            }
        }
    }
    test_log("pines", pines);
    test_log("west", west);
    test_log("east", east);
    test_log("bad", bad);
    test_log("first_bad", first_bad);
    test_pass();
}
"#;

/// The slope's game: the recipe, the pine, the maps and the check.
fn slope_game(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_scatter_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("playtests")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/scenes/models/pine.glb"),
        dir.join("models/pine.glb"),
    )
    .unwrap();
    std::fs::write(dir.join("test_slope.terrain.toml"), SLOPE_RECIPE).unwrap();
    std::fs::write(dir.join("playtests/forest.rhai"), SLOPE_FOREST).unwrap();
    // A sample a metre: flat to z = 32 m, then 0.5 m a metre (of 40)
    let heights = image::ImageBuffer::from_fn(97, 97, |_, z| {
        let h = (z as f32 - 32.0).max(0.0) * 0.5 / 40.0;
        image::Luma([(h * 65535.0).round() as u16])
    });
    heights.save(dir.join("slope.png")).unwrap();
    // A texel a metre: forest (layer 3, alpha) at x 16..32 and 64..80 m,
    // the lanes layer 0
    let splat = image::ImageBuffer::from_fn(96, 96, |x, _| {
        if (16..32).contains(&x) || (64..80).contains(&x) {
            image::Rgba([0u8, 0, 0, 255])
        } else {
            image::Rgba([255u8, 0, 0, 0])
        }
    });
    splat.save(dir.join("lanes.png")).unwrap();
    dir
}

/// A playtest of the slope's scene, its terrain naming `maps` (TOML lines
/// after `spec`); the check's log.
fn slope_run(dir: &Path, maps: &str) -> Value {
    let scene = format!(
        "[scene]\nname = \"Test Slope\"\n\n\
         [entities.slope]\narchetype = \"terrain\"\n\
         [entities.slope.transform]\nposition = [-48.0, 0.0, -48.0]\n\
         [entities.slope.terrain]\nspec = \"test_slope.terrain.toml\"\n{maps}"
    );
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args([
            "--json",
            "playtest",
            "game.scene.toml",
            "--test-script",
            "playtests/forest.rhai",
            "--schemas",
            &schemas,
            "--exit-after",
            "1",
        ])
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let d: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON document ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    d["log"].clone()
}

/// A terrain that names its own painted maps gets the forest its maps ask
/// for (#1985, from SkiMountain#10, whose `playtests/test_slope_forest.rhai`
/// this is): the recipe's rule planted on the scene's `heightmap` and
/// `splat_map`, every pine on the forest layer and the pitch, in both
/// strips. The same recipe with no maps of its own tests its flat, all
/// layer 0 bake, as every recipe alone always has, and plants nothing.
#[test]
fn a_terrain_that_paints_its_own_maps_gets_the_forest_they_ask_for() {
    let dir = slope_game("drawn_maps");

    let log = slope_run(
        &dir,
        "heightmap = \"slope.png\"\nsplat_map = \"lanes.png\"\n",
    );
    let pines = log["pines"].as_u64().unwrap();
    assert!(pines > 40, "{log:#}");
    assert_eq!(log["bad"], 0, "{log:#}");
    let (west, east) = (log["west"].as_u64().unwrap(), log["east"].as_u64().unwrap());
    assert!(west > 10 && east > 10, "{log:#}");
    assert_eq!(west + east, pines, "every pine in a strip: {log:#}");

    // The recipe alone: its bake is flat and all layer 0
    let alone = slope_run(&dir, "");
    assert_eq!(alone["pines"], 0, "{alone:#}");
}
