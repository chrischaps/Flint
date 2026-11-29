//! A terrain recipe's `[[scatter]]` in a playtest (#1825): the trees are
//! where the recipe puts them, the same every run, and their trunks stop a
//! ball. The recipe is the terrain package's golden `terrain-forest`
//! (`packages/terrain/goldens/scenes/forest.terrain.toml`), copied into a
//! game with the pine beside it.

use flint_core::components as comp;
use flint_terrain::scatter::{place, Placement};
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
            comp::TERRAIN,
            toml::from_str("spec = \"forest.terrain.toml\"").unwrap(),
        )
        .unwrap();
    let scene = dir.join("game.scene.toml");
    let project = flint_core::project::Project::for_scene(&scene);
    let made = flint_terrain::source::make_terrain(&world.view(id, comp::TERRAIN), &project, dir)
        .expect("the recipe makes a terrain");
    let recipe = made.recipe.as_ref().unwrap();
    place(
        &recipe.source.spec,
        &recipe.maps,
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
            comp::TERRAIN,
            toml::from_str("spec = \"forest.terrain.toml\"").unwrap(),
        )
        .unwrap();
    let project = flint_core::project::Project::for_scene(&solid.join("game.scene.toml"));
    let made =
        flint_terrain::source::make_terrain(&world.view(id, comp::TERRAIN), &project, &solid)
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
