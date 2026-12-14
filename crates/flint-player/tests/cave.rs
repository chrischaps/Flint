//! #2311's done-when, the player's half: a scene with a `cave` collides
//! and answers `cave_distance`.
//!
//! A ball is dropped in the grotto's hall, clear of its columns (the cave
//! package's golden recipe, `packages/cave/goldens/scenes/caves/`). With no
//! wall in the physics world it would fall forty metres in three seconds;
//! with the cave's solid it comes to rest on the hall's floor. A test
//! script asks the field at the hall's middle (open), deep in the rock
//! (closed) and for the recipe's named places.
//!
//! It plays through `flint_player::playtest`, the player's own frame loop:
//! the cave is the `cave` package's crate, which the launcher lists, so the
//! test asks the run's registry for it and passes over a build without it.

use flint_player::{playtest, PlaytestOptions};
use std::path::PathBuf;

const RECIPE: &str = include_str!("../../../packages/cave/goldens/scenes/caves/grotto.cave.toml");

/// The grotto, a ball over its floor and the test script.
const SCENE: &str = r#"
[scene]
name = "Cave playtest"

[entities.cavern.cave]
recipe = "caves/grotto.cave.toml"

[entities.ball.transform]
position = [2.5, -5.0, -1.5]
[entities.ball.rigidbody]
body_type = "dynamic"
[entities.ball.collider]
shape = "sphere"
radius = 0.4

[entities.probe.script]
source = "probe.rhai"
"#;

const PROBE: &str = r#"
fn on_init() {
    test_log("open", cave_distance(2.5, -5.0, -1.5));
    test_log("rock", cave_distance(0.0, -5.0, 30.0));
    let n = cave_normal(2.5, -7.9, -1.5);
    test_log("floor_normal_y", n.y);
    test_log("has_hall", cave_has_place("hall"));
    test_log("has_nowhere", cave_has_place("nowhere"));
    test_log("pool", cave_place("pool"));
    test_log("crawl_end", cave_place("crawl_end"));
}
"#;

/// The test's own project: the scene, the recipe, the script, and the
/// checkout's schemas (which bring every package's, the cave's too).
#[allow(clippy::disallowed_methods)] // a test writes its own project
fn project() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("flint_2311_cave_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("caves")).unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schemas = schemas.to_string_lossy().replace('\\', "/");
    std::fs::write(
        dir.join("flint.toml"),
        format!("[project]\nschemas = [\"{schemas}\"]\n"),
    )
    .unwrap();
    std::fs::write(dir.join("caves/grotto.cave.toml"), RECIPE).unwrap();
    std::fs::write(dir.join("scripts/probe.rhai"), PROBE).unwrap();
    let scene = dir.join("cave.scene.toml");
    std::fs::write(&scene, SCENE).unwrap();
    (dir, scene)
}

fn num(v: &serde_json::Value) -> f64 {
    v.as_f64().unwrap_or_else(|| panic!("a number: {v}"))
}

#[test]
fn a_ball_rests_on_the_caves_floor_and_scripts_ask_its_field() {
    if !flint_player::packages::registry().has("cave") {
        eprintln!("skipped: this build's launcher has no cave package");
        return;
    }
    let (dir, scene) = project();
    let mut options = PlaytestOptions::new(scene.to_string_lossy());
    options.frame_step = 1.0 / 60.0;
    options.exit_after = Some(3.0);
    options.dump = vec!["ball".into()];
    let report = playtest(&options);
    assert!(report.passed, "the run passes: {:#?}", report.failures);
    assert!(
        report.script_errors.is_empty(),
        "{:#?}",
        report.script_errors
    );

    // It fell, and the floor (flat at y = -8, give or take the rock's
    // roughness) held it
    let p = &report.entities["ball"]["transform"]["position"];
    let y = num(&p[1]);
    eprintln!("ball at {p}; log {:#?}", report.log);
    assert!(y < -6.5, "the ball fell from -5: it is at {y}");
    assert!(y > -9.0, "and the cave's floor held it: it is at {y}");

    // The field: open where the ball fell from (2.4 m to the nearest
    // stone), rock far off, and the floor's normal points up into the open
    let log = &report.log;
    assert!(num(&log["open"]) > 2.0, "{log:#?}");
    assert!(num(&log["rock"]) < -5.0, "{log:#?}");
    assert!(num(&log["floor_normal_y"]) > 0.5, "{log:#?}");
    assert_eq!(log["has_hall"], true, "{log:#?}");
    assert_eq!(log["has_nowhere"], false, "{log:#?}");
    assert!((num(&log["pool"]["y"]) + 7.5).abs() < 1e-4, "{log:#?}");
    assert!(
        (num(&log["crawl_end"]["x"]) - 17.0).abs() < 1e-4,
        "{log:#?}"
    );
    let _ = std::fs::remove_dir_all(dir);
}
