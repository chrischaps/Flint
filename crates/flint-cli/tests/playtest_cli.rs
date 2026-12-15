//! `flint playtest` (#714), end to end through the binary: a walk with
//! every kind of check passes and reports the same bytes twice, and each
//! way a run fails (a script's run-time error, a failed assertion,
//! `test_fail`, an `expect` that doesn't hold, a timeout, a load warning
//! under `--strict`) exits 1 and says where. No GPU: a playtest opens no
//! window, renderer or sound device. The Phase 4 tavern's own playtest,
//! which this file ran until the examples moved out (#984), runs in
//! flint-examples' CI.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// The repository's root, where the schemas are.
fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn flint(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run flint")
}

fn document(out: &Output) -> Value {
    let stdout = String::from_utf8_lossy(&out.stdout);
    serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is one JSON document ({e}):\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    })
}

/// The crate walks right while D (`move_right`) is held; past x = 3 it
/// opens the door once: an event, a `test_log` and a `test_assert`.
const WALKER: &str = "fn on_update() {\n\
    \x20   let c = get_entity(\"crate\");\n\
    \x20   let p = get_position(c);\n\
    \x20   if is_action_pressed(\"move_right\") {\n\
    \x20       set_position(c, p.x + 2.0 * delta_time(), p.y, p.z);\n\
    \x20   }\n\
    \x20   if p.x > 3.0 && persist_get(\"opened\") != true {\n\
    \x20       persist_set(\"opened\", true);\n\
    \x20       fire_event(\"door_opened\");\n\
    \x20       test_log(\"greeted\", true);\n\
    \x20       test_assert(p.x > 3.0, \"past the door\");\n\
    \x20   }\n\
    }\n";

/// Before anything moves, the walk, the door's event through a `wait`, and
/// what the script said through `test_log` and the store.
const WALK: &str = "0.0 expect crate transform.position.x < 1\n\
    0.0 expect no entities where counter.value > 0\n\
    0.2 down KeyD\n\
    0.2 wait crate transform.position.x > 3 within 3\n\
    0.2 up KeyD\n\
    0.2 wait event door_opened within 1\n\
    0.3 expect log greeted == true\n\
    0.3 expect persist opened == true\n";

/// The issue's first box: a scene's checked-in playtest, run here. The
/// crate walks to the door and opens it; every line of the input script
/// holds.
#[test]
fn a_walk_with_every_kind_of_check_passes() {
    let dir = project("walk", WALKER, WALK);
    let (out, d) = playtest(&dir, &["--exit-after", "4"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["passed"], true);
    assert_eq!(d["ended"], "exit_after");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 6, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    // The door's event, through a `wait`
    assert!(checks
        .iter()
        .any(|c| c["text"] == "event door_opened" && c["verb"] == "wait"));
    // The script said so, through test_log and test_assert
    assert_eq!(d["log"]["greeted"], true);
    let a = &d["assertions"][0];
    assert!(
        a["file"].as_str().unwrap().ends_with("scripts/game.rhai"),
        "{a}"
    );
    assert_eq!(
        (a["passed"].as_u64(), a["failed"].as_u64()),
        (Some(1), Some(0))
    );
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0);
    assert_eq!(d["warnings"]["counted"], true);
}

/// The issue's third box: two runs, byte-identical reports
#[test]
fn two_runs_write_the_same_bytes() {
    let dir = project("twice", WALKER, WALK);
    let mut reports = Vec::new();
    for n in 0..2 {
        let report = dir.join(format!("run{n}.json"));
        let report_arg = report.to_string_lossy().into_owned();
        let (out, d) = playtest(&dir, &["--exit-after", "4", "--report", &report_arg]);
        assert!(out.status.success(), "{d:#}");
        reports.push(std::fs::read(&report).unwrap());
    }
    assert!(!reports[0].is_empty());
    assert!(
        reports[0] == reports[1],
        "two runs differ:\n{}\n---\n{}",
        String::from_utf8_lossy(&reports[0]),
        String::from_utf8_lossy(&reports[1])
    );
}

/// #1766's repro: a player at the origin and a free 1 m crate 3 m ahead on
/// a flat floor, W held for 4 s. The player stopped at z = 2.19 against
/// the crate's face, the crate at 3.0; now it pushes the crate ahead.
#[test]
fn the_walker_pushes_a_crate_ahead_of_it() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("push");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Push\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [200.0, 1.0, 200.0]\n\n\
         [entities.player]\narchetype = \"player\"\n\
         [entities.player.transform]\nposition = [0.0, 1.0, 0.0]\n\n\
         [entities.crate]\n[entities.crate.transform]\nposition = [0.0, 0.5, 3.0]\n\
         [entities.crate.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.crate.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "0.0 expect crate transform.position.z < 3.01\n\
         0.2 down KeyW\n\
         1.2 expect crate transform.position.z > 4\n\
         4.2 expect crate transform.position.z > 15\n\
         4.2 expect player transform.position.z > 15\n\
         4.2 up KeyW\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "4.3", "--strict"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 4, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
}

// A scene with one scripted entity, its script and an input script, in a
/// folder of its own.
fn project(name: &str, script: &str, input: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Game\"\n\n\
         [entities.crate]\n[entities.crate.transform]\nposition = [0.0, 1.0, 0.0]\n\
         [entities.crate.counter]\nvalue = 0\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), script).unwrap();
    std::fs::write(dir.join("game.input.txt"), input).unwrap();
    dir
}

fn schemas() -> String {
    repo().join("schemas").to_string_lossy().into_owned()
}

fn playtest(dir: &Path, extra: &[&str]) -> (Output, Value) {
    let schemas = schemas();
    let mut args = vec![
        "--json",
        "playtest",
        "game.scene.toml",
        "--input-script",
        "game.input.txt",
        "--schemas",
        &schemas,
    ];
    args.extend(extra);
    let out = flint(dir, &args);
    let d = document(&out);
    (out, d)
}

fn kinds(d: &Value) -> Vec<String> {
    d["failures"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f["kind"].as_str().unwrap().to_string())
        .collect()
}

/// The issue's second box: a run-time error exits 1, with the script's file
/// and line in the JSON
#[test]
fn a_script_run_time_error_exits_1_with_file_and_line() {
    let dir = project(
        "run-time-error",
        "fn on_update() {\n    if total_time() > 0.5 {\n        let a = [1, 2];\n        let b = a[5];\n    }\n}\n",
        "",
    );
    let (out, d) = playtest(&dir, &["--exit-after", "1"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["passed"], false);
    let e = &d["script_errors"][0];
    assert!(
        e["file"].as_str().unwrap().ends_with("scripts/game.rhai"),
        "{e}"
    );
    assert_eq!(e["line"], 4, "{e}");
    assert_eq!(e["callback"], "on_update");
    assert_eq!(kinds(&d), ["script_error"]);
    assert_eq!(d["failures"][0]["line"], 4);
}

/// `test_assert` and `test_fail` fail the run at their file and line; the
/// first verdict ends it
#[test]
fn an_assertion_and_test_fail_say_where() {
    let dir = project(
        "assert-and-fail",
        "fn on_update() {\n\
         \x20   test_assert(total_time() < 0.25, \"still early\");\n\
         \x20   if total_time() >= 0.5 { test_fail(\"too late\"); }\n\
         }\n",
        "",
    );
    let (out, d) = playtest(&dir, &["--exit-after", "5"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "test_fail");
    assert!(d["game_time"].as_f64().unwrap() < 0.6, "ended at test_fail");
    assert_eq!(kinds(&d), ["assertion", "test_fail"]);
    assert_eq!(d["failures"][0]["line"], 2);
    assert_eq!(d["failures"][1]["line"], 3);
    assert_eq!(d["verdict"]["message"], "too late");
}

/// `test_pass()` ends the run passing, before `--timeout`; a run that
/// doesn't end itself by then fails
#[test]
fn test_pass_ends_the_run_and_a_timeout_fails_it() {
    let dir = project(
        "pass-or-timeout",
        "fn on_update() {\n\
         \x20   let c = get_entity(\"crate\");\n\
         \x20   set_field(c, \"counter\", \"value\", get_field(c, \"counter\", \"value\") + 1);\n\
         \x20   if persist_get(\"go\") == true && total_time() >= 1.0 { test_pass(); }\n\
         \x20   test_log(\"frames\", get_field(c, \"counter\", \"value\"));\n\
         }\n\
         fn on_init() { persist_set(\"go\", true); }\n",
        "0.5 expect crate counter.value > 20\n0.5 expect persist go == true\n0.5 expect log frames >= 30\n",
    );
    let (out, d) = playtest(&dir, &["--timeout", "3", "--dump", "crate"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass");
    assert_eq!(d["persist"]["go"], true);
    assert!(d["entities"]["crate"]["counter"]["value"].as_i64().unwrap() > 55);
    assert!(d["checks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["passed"] == true));

    // The same scene with nothing that ends it
    let dir = project("timeout", "fn on_update() { }\n", "");
    let (out, d) = playtest(&dir, &["--timeout", "0.5"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "timeout");
    assert_eq!(kinds(&d), ["timeout"]);
}

/// An input script's `down MouseLeft` and `up MouseLeft` reach a script as
/// a real hand's do (#2188): `is_mouse_just_pressed` on the frame the button
/// goes down, `is_mouse_just_released` on the frame it comes up, once each.
#[test]
fn a_scripted_click_is_just_pressed_then_just_released_once() {
    let dir = project(
        "mouse-release",
        "fn on_update() {\n\
         \x20   let c = get_entity(\"crate\");\n\
         \x20   let n = get_field(c, \"counter\", \"value\");\n\
         \x20   let t = total_time();\n\
         \x20   if is_mouse_just_pressed(0) {\n\
         \x20       test_assert(t >= 0.5 && t < 0.55, `pressed at ${t}`);\n\
         \x20   }\n\
         \x20   if is_mouse_just_released(0) {\n\
         \x20       test_assert(!is_mouse_pressed(0), \"up on its release frame\");\n\
         \x20       test_assert(t >= 1.0 && t < 1.05, `released at ${t}`);\n\
         \x20       set_field(c, \"counter\", \"value\", n + 1);\n\
         \x20   }\n\
         \x20   test_assert(!is_mouse_just_released(1), \"the right button never moved\");\n\
         \x20   if t > 1.5 {\n\
         \x20       test_assert(n == 1, `one release frame, saw ${n}`);\n\
         \x20       test_pass();\n\
         \x20   }\n\
         }\n",
        "0.0 mouse 320 200\n0.5 down MouseLeft\n1.0 up MouseLeft\n",
    );
    let (out, d) = playtest(&dir, &["--timeout", "3"]);
    assert_eq!(out.status.code(), Some(0), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
}

/// An `expect` that doesn't hold and a `wait` that times out are failures
/// naming the input script's line and what was found
#[test]
fn a_failed_expect_names_its_line_and_what_it_found() {
    let dir = project(
        "expect",
        "fn on_update() { }\n",
        "0.2 expect crate transform.position.y > 5\n0.3 wait entities where counter.value == 9 within 0.4\n",
    );
    let (out, d) = playtest(&dir, &["--exit-after", "1"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(kinds(&d), ["check", "check"]);
    let first = &d["checks"][0];
    assert_eq!(first["line"], 1);
    assert_eq!(first["found"], "transform.position.y = 1");
    let second = &d["checks"][1];
    assert_eq!(second["why"], "timed out after 0.4 s");
    assert_eq!(second["found"], "0 matches");
}

/// `--strict`: a warning while the scene loads fails the run (the scene's
/// `counter` is a component no schema declares), and so does what `flint
/// check` finds first. A script the scene names that isn't there is a
/// script error, strict or not.
#[test]
fn strict_fails_a_load_warning() {
    let dir = project("strict", "fn on_update() { }\n", "");
    let (out, d) = playtest(&dir, &["--exit-after", "0.2"]);
    assert!(out.status.success(), "{d:#}");
    assert!(d["warnings"]["at_load"].as_u64().unwrap() >= 1, "{d:#}");
    let (out, d) = playtest(&dir, &["--exit-after", "0.2", "--strict"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    let k = kinds(&d);
    assert!(k.contains(&"load_warning".to_string()), "{k:?}");
    assert!(k.contains(&"preflight".to_string()), "{k:?}");
    assert!(d["preflight"]["diagnostics"].is_array(), "{d:#}");

    let scene = std::fs::read_to_string(dir.join("game.scene.toml")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        scene.replace("source = \"game.rhai\"", "source = \"gone.rhai\""),
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "0.2"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(kinds(&d), ["script_error"]);
    assert_eq!(d["script_errors"][0]["callback"], "load");
}

/// The text form: PASS or FAIL, then a line a failure
#[test]
fn the_text_says_fail_and_each_failure() {
    let dir = project(
        "text",
        "fn on_update() { test_assert(false, \"never\"); }\n",
        "",
    );
    let schemas = schemas();
    let out = flint(
        &dir,
        &[
            "playtest",
            "game.scene.toml",
            "--schemas",
            &schemas,
            "--exit-after",
            "0.1",
        ],
    );
    assert_eq!(out.status.code(), Some(1));
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(text.starts_with("FAIL game.scene.toml"), "{text}");
    assert!(text.contains("assertion: "), "{text}");
    assert!(text.contains("game.rhai:1: never"), "{text}");
}

// --test-script (#1192): a playtest's own Rhai checks, outside the game's
// scripts

/// The game: the crate walks right while D is held and picks up each coin
/// it passes. Nothing in it is a test.
const COIN_GAME: &str = "fn on_update() {\n\
    \x20   let c = get_entity(\"crate\");\n\
    \x20   let p = get_position(c);\n\
    \x20   if is_action_pressed(\"move_right\") {\n\
    \x20       set_position(c, p.x + 2.0 * delta_time(), p.y, p.z);\n\
    \x20   }\n\
    \x20   for coin in find_entities_with(\"coin\") {\n\
    \x20       if p.x >= get_position(coin).x { set_field(coin, \"coin\", \"taken\", true); }\n\
    \x20   }\n\
    }\n";

/// The checks a game script couldn't hold without mixing tests in: the
/// coins counted every frame, a value watched over time (the crate never
/// walks back), and the run ended once all three are taken.
const COIN_CHECKS: &str = "let last_x = -1000.0;\n\
    fn on_update() {\n\
    \x20   let x = get_position(get_entity(\"crate\")).x;\n\
    \x20   test_assert(x >= last_x, \"the crate never walks back\");\n\
    \x20   last_x = x;\n\
    \x20   let taken = 0;\n\
    \x20   for coin in find_entities_with(\"coin\") {\n\
    \x20       if get_field(coin, \"coin\", \"taken\") == true { taken += 1; }\n\
    \x20   }\n\
    \x20   test_log(\"coins\", taken);\n\
    \x20   if taken == 3 { test_pass(); }\n\
    }\n";

/// A scene with a crate, three coins and the game's script, its input
/// script, and a playtest folder beside it holding `checks`.
fn coin_project(name: &str, checks: &[(&str, &str)]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("playtests")).unwrap();
    let mut scene = String::from(
        "[scene]\nname = \"Coins\"\n\n\
         [entities.crate]\n[entities.crate.transform]\nposition = [0.0, 1.0, 0.0]\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n",
    );
    for (n, x) in [("coin_a", 1.0), ("coin_b", 2.0), ("coin_c", 3.0)] {
        scene.push_str(&format!(
            "\n[entities.{n}]\n[entities.{n}.transform]\nposition = [{x:.1}, 1.0, 0.0]\n\
             [entities.{n}.coin]\ntaken = false\n"
        ));
    }
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), COIN_GAME).unwrap();
    std::fs::write(dir.join("game.input.txt"), "0.2 down KeyD\n").unwrap();
    for (file, text) in checks {
        std::fs::write(dir.join("playtests").join(file), text).unwrap();
    }
    dir
}

/// The issue's box: the checks run from a file of the playtest's, with the
/// scene and its scripts as they are. They see the whole world, keep state
/// between frames and end the run with `test_pass`; the report names their
/// file and the entity they ran on, which `--dump` shows.
#[test]
fn a_test_script_checks_the_game_without_touching_the_scene() {
    let dir = coin_project("test-script", &[("coins.rhai", COIN_CHECKS)]);
    let scene_before = std::fs::read(dir.join("game.scene.toml")).unwrap();
    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/coins.rhai",
            "--timeout",
            "5",
            "--dump",
            "playtest",
        ],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    // Coins at 1, 2 and 3 m, the crate at 2 m/s from t = 0.2
    let t = d["game_time"].as_f64().unwrap();
    assert!((1.6..1.8).contains(&t), "all three taken at {t}");
    assert_eq!(d["log"]["coins"], 3);
    assert_eq!(d["verdict"]["entity"], "playtest");
    assert!(d["verdict"]["file"]
        .as_str()
        .unwrap()
        .ends_with("playtests/coins.rhai"));
    let a = &d["assertions"][0];
    assert_eq!(a["entity"], "playtest", "{a}");
    assert!(a["file"]
        .as_str()
        .unwrap()
        .ends_with("playtests/coins.rhai"));
    assert_eq!(a["failed"], 0);
    assert!(a["passed"].as_u64().unwrap() > 90, "every frame: {a}");
    assert_eq!(
        d["entities"]["playtest"]["script"]["source"],
        "playtests/coins.rhai"
    );
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0);
    // Nothing of the test is in the game
    assert_eq!(
        std::fs::read(dir.join("game.scene.toml")).unwrap(),
        scene_before
    );
    assert!(!COIN_GAME.contains("test_"));

    // Without the checks nothing ends the run
    let (out, d) = playtest(&dir, &["--timeout", "3"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "timeout");
}

/// Repeatable: each script on an entity of its own, and a failure names the
/// one it came from
#[test]
fn two_test_scripts_run_side_by_side_and_say_which_failed() {
    let dir = coin_project(
        "two-test-scripts",
        &[
            ("coins.rhai", COIN_CHECKS),
            (
                "height.rhai",
                "fn on_update() {\n\
                 \x20   test_assert(get_position(get_entity(\"crate\")).y > 2.0, \"the crate is up high\");\n\
                 }\n",
            ),
        ],
    );
    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/coins.rhai",
            "--test-script",
            "playtests/height.rhai",
            "--timeout",
            "5",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    // The first script still ended the run
    assert_eq!(d["ended"], "test_pass");
    assert_eq!(kinds(&d), ["assertion"]);
    let f = &d["failures"][0];
    assert!(f["file"]
        .as_str()
        .unwrap()
        .ends_with("playtests/height.rhai"));
    assert_eq!(f["line"], 2);
    let entities: Vec<&str> = d["assertions"]
        .as_array()
        .unwrap()
        .iter()
        .map(|a| a["entity"].as_str().unwrap())
        .collect();
    assert_eq!(entities, ["playtest", "playtest_2"], "{d:#}");
}

/// #1663: a test script that calls `test_pass()` decides the run, so with
/// neither `--exit-after` nor `--timeout` the default end is a timeout, not
/// a pass, and the report names the script it waited for. A script that only
/// watches (asserts, `test_fail`) still passes there, and `--exit-after`
/// still ends a run passing.
#[test]
fn a_test_script_that_passes_the_run_makes_the_default_end_a_timeout() {
    // The checks pass only once all three coins are taken and 12 s have
    // gone, past the default 10 s
    let slow = COIN_CHECKS.replace("if taken == 3", "if taken == 3 && total_time() > 12.0");
    let dir = coin_project(
        "default-end",
        &[
            ("slow.rhai", slow.as_str()),
            ("coins.rhai", COIN_CHECKS),
            (
                "watch.rhai",
                "fn on_update() {\n\
                 \x20   test_assert(get_position(get_entity(\"crate\")).y > 0.5, \"the crate stays up\");\n\
                 \x20   if get_position(get_entity(\"crate\")).x < -1.0 { test_fail(\"walked back\"); }\n\
                 }\n",
            ),
        ],
    );

    // The test track's case: the verdict comes after the default end
    let (out, d) = playtest(&dir, &["--test-script", "playtests/slow.rhai"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "timeout");
    assert_eq!(kinds(&d), ["timeout"]);
    assert!(
        (d["game_time"].as_f64().unwrap() - 10.0).abs() < 1e-6,
        "{d:#}"
    );
    let awaited = d["awaits_verdict"].as_array().unwrap();
    assert_eq!(awaited.len(), 1, "{d:#}");
    assert!(awaited[0]
        .as_str()
        .unwrap()
        .ends_with("playtests/slow.rhai"));
    let why = d["failures"][0]["message"].as_str().unwrap();
    assert!(
        why.contains("slow.rhai") && why.contains("test_pass()") && why.contains("--timeout"),
        "{why}"
    );

    // Given time, it passes; given an end, the end passes as before
    let (out, d) = playtest(
        &dir,
        &["--test-script", "playtests/slow.rhai", "--timeout", "15"],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass");
    assert!(d.get("awaits_verdict").is_none(), "{d:#}");
    let (out, d) = playtest(
        &dir,
        &["--test-script", "playtests/slow.rhai", "--exit-after", "10"],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "exit_after");
    assert!(d.get("awaits_verdict").is_none(), "{d:#}");

    // A verdict before the default end passes, the script still named
    let (out, d) = playtest(&dir, &["--test-script", "playtests/coins.rhai"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass");
    assert_eq!(d["awaits_verdict"].as_array().unwrap().len(), 1, "{d:#}");

    // A script that only watches never passes the run, so the default end
    // still does
    let (out, d) = playtest(&dir, &["--test-script", "playtests/watch.rhai"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "exit_after");
    assert!(d.get("awaits_verdict").is_none(), "{d:#}");
}

/// A test script that isn't there stops the run before it starts; one that
/// doesn't compile, or finds its entity's name taken, is a script error
#[test]
fn a_broken_test_script_fails_the_run_and_says_why() {
    let dir = coin_project(
        "broken-test-script",
        &[("broken.rhai", "fn on_update() {\n    let x = ;\n}\n")],
    );
    let (out, d) = playtest(&dir, &["--test-script", "playtests/gone.rhai"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "start_failed");
    let why = d["failures"][0]["message"].as_str().unwrap();
    assert!(
        why.contains("--test-script") && why.contains("gone.rhai"),
        "{why}"
    );

    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/broken.rhai",
            "--exit-after",
            "0.2",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(kinds(&d), ["script_error"]);
    let e = &d["script_errors"][0];
    assert_eq!(e["callback"], "compile", "{e}");
    assert_eq!(e["entity"], "playtest");
    assert_eq!(e["line"], 2);

    // A scene that has a `playtest` of its own
    let scene = std::fs::read_to_string(dir.join("game.scene.toml")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        format!("{scene}\n[entities.playtest]\n"),
    )
    .unwrap();
    std::fs::write(dir.join("playtests/ok.rhai"), "fn on_update() { }\n").unwrap();
    let (out, d) = playtest(
        &dir,
        &["--test-script", "playtests/ok.rhai", "--exit-after", "0.2"],
    );
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(kinds(&d), ["script_error"]);
    let e = &d["script_errors"][0];
    assert_eq!(e["callback"], "load", "{e}");
    assert!(
        e["message"]
            .as_str()
            .unwrap()
            .contains("already has an entity named `playtest`"),
        "{e}"
    );
}

/// `--strict` holds the test scripts to the script API before the run, as
/// it does the scene's: a misspelt `test_assert` is a pre-flight failure at
/// its line, where without it the run finds it only when the line runs
#[test]
fn strict_checks_the_test_scripts_too() {
    let dir = coin_project(
        "strict-test-script",
        &[(
            "typo.rhai",
            "fn on_update() {\n    if total_time() > 9.0 { test_asert(false, \"late\"); }\n}\n",
        )],
    );
    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/typo.rhai",
            "--exit-after",
            "0.2",
        ],
    );
    assert!(out.status.success(), "never reached: {d:#}");
    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/typo.rhai",
            "--exit-after",
            "0.2",
            "--strict",
        ],
    );
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    let typo = d["failures"]
        .as_array()
        .unwrap()
        .iter()
        .find(|f| f["kind"] == "preflight" && f["message"].as_str().unwrap().contains("test_asert"))
        .unwrap_or_else(|| panic!("no pre-flight failure for the typo: {d:#}"));
    assert!(typo["file"]
        .as_str()
        .unwrap()
        .ends_with("playtests/typo.rhai"));
    assert_eq!(typo["line"], 2);
    assert!(d["preflight"]["scripts"]
        .as_array()
        .unwrap()
        .iter()
        .any(|s| s.as_str().unwrap().ends_with("playtests/typo.rhai")));
}

/// A scene change: each scene the run enters gets the checks afresh (their
/// `on_init` runs in both), and what they recorded before it is kept
#[test]
fn test_scripts_follow_the_run_into_the_next_scene() {
    let dir = project(
        "test-script-transition",
        "fn on_update() {\n\
         \x20   if total_time() > 0.3 && get_current_scene().ends_with(\"game.scene.toml\") {\n\
         \x20       load_scene(\"next.scene.toml\");\n\
         \x20   }\n\
         }\n",
        "",
    );
    std::fs::write(
        dir.join("next.scene.toml"),
        "[scene]\nname = \"Next\"\n\n\
         [entities.lamp]\n[entities.lamp.transform]\nposition = [0.0, 2.0, 0.0]\n",
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("playtests")).unwrap();
    std::fs::write(
        dir.join("playtests/scenes.rhai"),
        "fn on_init() {\n\
         \x20   if get_current_scene().ends_with(\"next.scene.toml\") {\n\
         \x20       test_log(\"in_next\", get_entity(\"lamp\") != -1);\n\
         \x20   } else {\n\
         \x20       test_log(\"in_first\", get_entity(\"crate\") != -1);\n\
         \x20       test_assert(true, \"the first scene's check\");\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    let (out, d) = playtest(
        &dir,
        &[
            "--test-script",
            "playtests/scenes.rhai",
            "--exit-after",
            "1",
        ],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["log"]["in_first"], true, "{d:#}");
    assert_eq!(d["log"]["in_next"], true, "{d:#}");
    assert_eq!(d["assertions"][0]["passed"], 1);
}

/// Every file under `dir` with its bytes, to show a run wrote nothing.
fn files_under(dir: &Path) -> std::collections::BTreeMap<PathBuf, Vec<u8>> {
    let mut found = std::collections::BTreeMap::new();
    let mut todo = vec![dir.to_path_buf()];
    while let Some(d) = todo.pop() {
        for entry in std::fs::read_dir(&d).unwrap() {
            let path = entry.unwrap().path();
            if path.is_dir() {
                todo.push(path);
            } else {
                found.insert(path.clone(), std::fs::read(&path).unwrap());
            }
        }
    }
    found
}

/// Version 1 kept `coins`; version 2 keeps `gold`, ten to a coin.
const MIGRATE: &str = "fn on_persist_migrate(from) {\n\
    \x20   persist_set(\"gold\", persist_get(\"coins\") * 10);\n\
    \x20   persist_remove(\"coins\");\n\
    \x20   test_log(\"migrated_from\", from);\n\
    }\n\
    fn on_init() {\n\
    \x20   test_log(\"version\", persist_version());\n\
    \x20   let visits = persist_get(\"visits\");\n\
    \x20   if visits == () { visits = 0; }\n\
    \x20   persist_set(\"visits\", visits + 1);\n\
    \x20   persist_save();\n\
    }\n";

/// #1193: a returning player's save at an older version. The run loads it
/// as the player would, the scripts migrate it, the report says what the
/// run made of it, and not one file in the project changed, the save
/// least of all.
#[test]
fn a_playtest_starts_from_a_save_migrates_it_and_writes_nothing() {
    let dir = project(
        "save-from",
        MIGRATE,
        "0.1 expect persist gold == 30\n0.1 expect persist visits == 5\n",
    );
    std::fs::write(dir.join("flint.toml"), "[project]\nsave_version = 2\n").unwrap();
    std::fs::create_dir_all(dir.join("saves")).unwrap();
    let save = "coins = 3\nvisits = 4\n\n[meta]\nversion = 1\n";
    std::fs::write(dir.join("saves/returning.toml"), save).unwrap();
    let before = files_under(&dir);

    let (out, d) = playtest(
        &dir,
        &["--save-from", "saves/returning.toml", "--exit-after", "0.5"],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["log"]["migrated_from"], 1);
    assert_eq!(d["log"]["version"], 2, "on_init sees the migrated data");
    assert_eq!(d["persist"]["gold"], 30);
    assert_eq!(d["persist"]["visits"], 5);
    assert!(d["persist"].get("coins").is_none(), "{d:#}");
    let s = &d["save"];
    assert_eq!(s["file"], "saves/returning.toml");
    assert_eq!(s["loaded"], "read");
    assert_eq!(s["keys"], 2);
    assert_eq!(s["version"], 1);
    assert_eq!(s["game_version"], 2);
    assert_eq!(s["version_at_end"], 2);
    assert_eq!(s["untouched"], true);
    assert!(s.get("error").is_none());
    assert_eq!(files_under(&dir), before, "the run wrote nothing");

    // The same run again is the same bytes, the save still as it was
    let (_, again) = playtest(
        &dir,
        &["--save-from", "saves/returning.toml", "--exit-after", "0.5"],
    );
    assert_eq!(again, d);
    assert_eq!(files_under(&dir), before);

    // With no save the store begins empty, at the game's version
    let (_, fresh) = playtest(&dir, &["--exit-after", "0.5"]);
    assert_eq!(fresh["persist"]["visits"], 1);
    assert!(fresh["log"].get("migrated_from").is_none());
    assert!(fresh.get("save").is_none(), "{fresh:#}");

    // The text says where the run began
    let schemas = schemas();
    let out = flint(
        &dir,
        &[
            "playtest",
            "game.scene.toml",
            "--schemas",
            &schemas,
            "--save-from",
            "saves/returning.toml",
            "--exit-after",
            "0.2",
        ],
    );
    let text = String::from_utf8_lossy(&out.stdout);
    assert!(
        text.contains(
            "from save saves/returning.toml: read 2 keys at version 1 (the game's 2), \
             at 2 by the end; the file is untouched"
        ),
        "{text}"
    );
    assert_eq!(files_under(&dir), before);
}

/// A save that doesn't parse: the store begins empty and scripts read
/// `persist_corrupt()`, as in play, but nothing is renamed `.bak`: the
/// file stays where it is with its bytes, and the run still passes.
#[test]
fn a_corrupt_save_is_reported_to_scripts_and_left_where_it_is() {
    let dir = project(
        "save-corrupt",
        "fn on_init() {\n\
         \x20   let c = persist_corrupt();\n\
         \x20   test_assert(c != (), \"the script hears the save was corrupt\");\n\
         \x20   test_log(\"corrupt_file\", c.file);\n\
         \x20   test_log(\"keys\", persist_keys().len());\n\
         \x20   persist_set(\"fresh\", true);\n\
         \x20   persist_save();\n\
         }\n",
        "",
    );
    std::fs::write(dir.join("broken.toml"), "coins = [1, 2\n").unwrap();
    let before = files_under(&dir);

    let (out, d) = playtest(&dir, &["--save-from", "broken.toml", "--exit-after", "0.3"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["log"]["corrupt_file"], "broken.toml");
    assert_eq!(d["log"]["keys"], 0);
    assert_eq!(d["persist"]["fresh"], true);
    assert_eq!(d["save"]["loaded"], "corrupt");
    assert_eq!(d["save"]["keys"], 0);
    assert_eq!(d["save"]["untouched"], true);
    assert!(
        d["save"]["error"].as_str().unwrap().contains("parse error"),
        "{d:#}"
    );
    assert_eq!(files_under(&dir), before, "no .bak, no new save");
}

/// A save file that isn't there is a run that didn't start, not an empty
/// store: the run was asked to begin from that file.
#[test]
fn a_missing_save_fails_the_start() {
    let dir = project("save-missing", "fn on_update() { }\n", "");
    let (out, d) = playtest(&dir, &["--save-from", "nope.toml"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "start_failed");
    assert_eq!(kinds(&d), ["start"]);
    let message = d["failures"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("--save-from: cannot read nope.toml"),
        "{message}"
    );
    assert!(!dir.join("nope.toml").exists());
}

/// #1776: `--expression-timeline` steers a playtest as it steers
/// `flint-player`. Each state reaches `on_expression` on the frame its time
/// falls in, on the playtest's stepped clock: station 2 from the first
/// frame, station 6 at 1.5 s, and the input script's checks see each.
#[test]
fn an_expression_timeline_steers_the_run_at_its_game_times() {
    let dir = project(
        "expression-timeline",
        "fn on_expression(state) {\n\
         \x20   let c = get_entity(\"crate\");\n\
         \x20   set_field(c, \"counter\", \"value\", state.station);\n\
         \x20   test_log(\"station\", state.station);\n\
         \x20   test_log(\"at\", total_time());\n\
         \x20   if state.cut == true { test_log(\"cut\", true); }\n\
         }\n",
        "0.5 expect crate counter.value == 2\n\
         1.4 expect log station == 2\n\
         1.6 expect crate counter.value == 6\n\
         1.6 expect log cut == true\n",
    );
    std::fs::write(
        dir.join("stations.timeline.json"),
        r#"{"events": [
            {"t": 0, "station": 2},
            {"t": 1.5, "station": 6, "cut": true}
        ]}"#,
    )
    .unwrap();
    let args = [
        "--exit-after",
        "2",
        "--expression-timeline",
        "stations.timeline.json",
        "--dump",
        "crate",
    ];
    let (out, d) = playtest(&dir, &args);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 4, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    // A timeline's numbers are JSON's, so the field holds 6.0
    assert_eq!(
        d["entities"]["crate"]["counter"]["value"].as_f64(),
        Some(6.0)
    );
    // The last state arrived on the frame 1.5 s falls in: 90 steps of 1/60
    // sum to a hair under 1.5, which the timeline takes as 1.5
    let at = d["log"]["at"].as_f64().unwrap();
    assert!((1.5 - 1e-9..1.5 + 1.0 / 60.0).contains(&at), "{at}");
    // And the same bytes twice, as every playtest
    let (_, again) = playtest(&dir, &args);
    assert_eq!(d, again);

    // A timeline that isn't there fails the start, naming it, before the scene loads
    let (out, d) = playtest(&dir, &["--expression-timeline", "nope.timeline.json"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "start_failed");
    assert_eq!(kinds(&d), ["start"]);
    let message = d["failures"][0]["message"].as_str().unwrap();
    assert!(message.contains("nope.timeline.json"), "{message}");
}

/// #1343: a terrain is ground in a playtest too. A player dropped from
/// 12 m over a hill comes to rest on it, where `flint-player` stands it
/// (y = 6.11 on this hill), and `terrain_height` answers in the scripts as
/// it does in a window. A playtest opens no renderer, so the terrain
/// package's ground reader makes the ground its scene binder would have.
#[test]
fn a_player_dropped_on_a_terrain_comes_to_rest_on_it() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("terrain");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("terrain")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/scenes/terrain/heightmap_33.png"),
        dir.join("terrain/heightmap_33.png"),
    )
    .unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Hill\"\n\n\
         [entities.ground]\narchetype = \"terrain\"\n\
         [entities.ground.transform]\nposition = [-32.0, 0.0, -32.0]\n\
         [entities.ground.terrain]\nheightmap = \"./terrain/heightmap_33.png\"\n\
         width = 64.0\ndepth = 64.0\nheight_scale = 6.0\nchunk_resolution = 8\n\n\
         [entities.player]\n[entities.player.transform]\nposition = [0.0, 12.0, 0.0]\n\
         [entities.player.rigidbody]\nbody_type = \"kinematic\"\n\
         [entities.player.collider]\nshape = \"capsule\"\nsize = [0.6, 1.8, 0.6]\n\
         [entities.player.character_controller]\nmove_speed = 5.0\n\n\
         [entities.probe]\n[entities.probe.script]\nsource = \"probe.rhai\"\n",
    )
    .unwrap();
    // The ground under the player, and how far above it the player stands
    std::fs::write(
        dir.join("scripts/probe.rhai"),
        "fn on_update() {\n\
         \x20   let p = get_position(get_entity(\"player\"));\n\
         \x20   let g = terrain_height(p.x, p.z);\n\
         \x20   test_log(\"ground\", g);\n\
         \x20   test_log(\"above_ground\", p.y - g);\n\
         }\n",
    )
    .unwrap();
    // Fallen and settled by 3 s, and still there at the end
    std::fs::write(
        dir.join("game.input.txt"),
        "0.0 expect player transform.position.y > 11\n\
         3.0 expect player transform.position.y > 5\n\
         3.0 expect log ground > 4\n\
         3.0 expect log above_ground > 0.5\n\
         3.0 expect log above_ground < 2\n\
         4.9 expect player transform.position.y > 5\n\
         4.9 expect log above_ground < 2\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 7, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    assert_eq!(d["warnings"]["while_running"], 0, "{d:#}");
}

/// #1733: a script's `set_position` on the player holds. The director
/// moves the standing player 8 m across and 2 m up at 1 s; it is there the
/// frames after, falls onto the floor and stands there two seconds on.
/// Before, the first-person controller's next step swept from the body's
/// old pose and wrote it back over the script's, so the move lasted one
/// frame (Relief's walk from the tour's camera).
#[test]
fn a_player_moved_by_set_position_stays_where_it_was_put() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("teleport");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Teleport\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [40.0, 1.0, 40.0]\n\n\
         [entities.player]\n[entities.player.transform]\nposition = [0.0, 1.0, 0.0]\n\
         [entities.player.rigidbody]\nbody_type = \"kinematic\"\n\
         [entities.player.collider]\nshape = \"capsule\"\nsize = [0.6, 1.8, 0.6]\n\
         [entities.player.character_controller]\nmove_speed = 5.0\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/game.rhai"),
        "fn on_update() {\n\
         \x20   let p = get_entity(\"player\");\n\
         \x20   if persist_get(\"moved\") != true && total_time() >= 1.0 {\n\
         \x20       test_log(\"before_x\", get_position(p).x);\n\
         \x20       set_position(p, 8.0, 3.0, -6.0);\n\
         \x20       persist_set(\"moved\", true);\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "1.1 expect player transform.position.x > 7.99\n\
         1.1 expect player transform.position.z < -5.99\n\
         1.1 expect player transform.position.y > 2.5\n\
         3.0 expect player transform.position.x > 7.99\n\
         3.0 expect player transform.position.z < -5.99\n\
         3.0 expect player transform.position.y < 1.5\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "3.2"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    assert!(d["log"]["before_x"].as_f64().unwrap().abs() < 0.01, "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 6, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
}

/// #1769: a `mesh` collider whose triangles come from a procgen spec has
/// them in a playtest too. Two slabs, each the mock generator's unit cube
/// drawn 8 m wide: `drawn`'s collider is the spec it draws, `hull`'s a spec
/// only `collider.model` names. A playtest opens no renderer, so the
/// procgen package makes the triangles alone, as the terrain's ground
/// reader does its ground (#1343). Without them each slab is a box of its
/// 0.2 m `size` (1.6 m wide here), and a ball dropped 3 m out falls past it.
#[test]
fn a_ball_dropped_on_a_procgen_mesh_collider_comes_to_rest_on_it() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("procgen-collider");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("specs")).unwrap();
    for name in ["slab", "slab_hull"] {
        std::fs::write(
            dir.join(format!("specs/{name}.procgen.toml")),
            format!(
                "generator = \"mock\"\n[meta]\nname = \"{name}\"\nversion = \"1.0.0\"\n\
                 [seed]\nmode = \"fixed\"\nvalue = 7\n"
            ),
        )
        .unwrap();
    }
    let slab = |name: &str, z: f32, collider_model: &str| {
        format!(
            "[entities.{name}]\n[entities.{name}.transform]\nposition = [0.0, 0.0, {z}]\n\
             scale = [8.0, 1.0, 8.0]\n\
             [entities.{name}.model]\nasset = \"slab\"\n\
             [entities.{name}.rigidbody]\nbody_type = \"static\"\n\
             [entities.{name}.collider]\nshape = \"mesh\"\nsize = [0.2, 0.2, 0.2]\n{collider_model}\n"
        )
    };
    let ball = |name: &str, z: f32| {
        format!(
            "[entities.{name}]\n[entities.{name}.transform]\nposition = [3.0, 6.0, {z}]\n\
             [entities.{name}.rigidbody]\nbody_type = \"dynamic\"\n\
             [entities.{name}.collider]\nshape = \"sphere\"\nsize = [1.0, 1.0, 1.0]\n\n"
        )
    };
    std::fs::write(
        dir.join("game.scene.toml"),
        format!(
            "[scene]\nname = \"Slabs\"\n\n{}{}{}{}",
            slab("drawn", 0.0, ""),
            ball("on_drawn", 0.0),
            slab("hull", 20.0, "model = \"slab_hull\"\n"),
            ball("on_hull", 20.0),
        ),
    )
    .unwrap();
    // The cube's top is y = 0.5 and the ball's radius 0.5: each rests at 1
    std::fs::write(
        dir.join("game.input.txt"),
        "0.0 expect on_drawn transform.position.y > 5\n\
         3.0 expect on_drawn transform.position.y > 0.95\n\
         3.0 expect on_drawn transform.position.y < 1.05\n\
         3.0 expect on_hull transform.position.y > 0.95\n\
         3.0 expect on_hull transform.position.y < 1.05\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "3.5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 5, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    // No collider fell back to its box, and physics looked for no file
    // (the load summary's `missing-asset` for a spec only `collider.model`
    // names is the schema's, #1768)
    let said = d["warnings"]["messages"].to_string();
    assert!(!said.contains("no triangles"), "{said}");
    assert!(!said.contains("collider: model"), "{said}");
}

/// #1651: a `spline_mesh` got its collider only from the renderer's sweep,
/// so in a playtest with no renderer FlintKart's karts fell through the
/// road. Three rings of road, each with a ball dropped on a control point
/// (which the path passes through): one swept whole, one in chunks, and
/// one that says `collider = false`. The first two hold their ball on the
/// road's top (y = 0.2, the ball's radius 0.5: it rests at 0.7); the third
/// lets it fall. The paths' `spline_data`, which the script spline
/// functions read, is there headless too.
#[test]
fn a_ball_dropped_on_a_swept_road_rests_on_it_with_no_renderer() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("spline-road");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("splines")).unwrap();
    let ring = |z: f32| {
        format!(
            "[spline]\nclosed = true\n\n[sampling]\nspacing = 0.5\n\n\
             [[control_points]]\nposition = [0, 0, {}]\n\n\
             [[control_points]]\nposition = [6, 0, {z}]\n\n\
             [[control_points]]\nposition = [0, 0, {}]\n\n\
             [[control_points]]\nposition = [-6, 0, {z}]\n",
            z + 6.0,
            z - 6.0,
        )
    };
    let road = |name: &str, z: f32, extra: &str| {
        std::fs::write(dir.join(format!("splines/{name}.spline.toml")), ring(z)).unwrap();
        format!(
            "[entities.{name}.spline]\nfile = \"splines/{name}.spline.toml\"\n\
             [entities.{name}_road.spline_mesh]\nspline = \"{name}\"\n\
             width = 3.0\nheight = 0.4\n{extra}\n\
             [entities.on_{name}]\n[entities.on_{name}.transform]\n\
             position = [0.0, 4.0, {}]\n\
             [entities.on_{name}.rigidbody]\nbody_type = \"dynamic\"\n\
             [entities.on_{name}.collider]\nshape = \"sphere\"\nsize = [1.0, 1.0, 1.0]\n\n",
            z + 6.0
        )
    };
    std::fs::write(
        dir.join("game.scene.toml"),
        format!(
            "[scene]\nname = \"Rings\"\n\n{}{}{}",
            road("whole", 0.0, ""),
            road("chunked", 40.0, "chunk_size = 8\n"),
            road("ghost", 80.0, "collider = false\n"),
        ),
    )
    .unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "0.0 expect whole spline_data.sample_count > 10\n\
         0.0 expect 1 entities where spline_chunk.chunk_index == 0\n\
         3.0 expect on_whole transform.position.y > 0.65\n\
         3.0 expect on_whole transform.position.y < 0.75\n\
         3.0 expect on_chunked transform.position.y > 0.65\n\
         3.0 expect on_chunked transform.position.y < 0.75\n\
         3.0 expect on_ghost transform.position.y < -5\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "3.5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 7, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
}

/// #1764: physics writes a dynamic body's pose as `rotation_quat`, and
/// `get_rotation` read only `rotation`, the scene's zeros, however far the
/// body had turned. A plank hinged at one end to a post falls about z onto
/// its -40 degree limit; `get_rotation` says so, and agrees with the angle
/// the quaternion holds every frame on the way down.
#[test]
fn get_rotation_reads_a_body_physics_has_turned() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("hinged-plank");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Hinge\"\n\n\
         [entities.post]\n[entities.post.transform]\nposition = [-1.0, 3.0, 0.0]\n\
         [entities.post.rigidbody]\nbody_type = \"static\"\n\n\
         [entities.plank]\n[entities.plank.transform]\nposition = [0.0, 3.0, 0.0]\n\
         [entities.plank.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.plank.collider]\nshape = \"box\"\nsize = [2.0, 0.2, 0.5]\n\
         [entities.plank.joint]\ntype = \"hinge\"\nparent = \"post\"\n\
         anchor = [-1.0, 0.0, 0.0]\naxis = [0.0, 0.0, 1.0]\nlimits = [-40.0, 0.0]\n\n\
         [entities.probe]\n[entities.probe.script]\nsource = \"probe.rhai\"\n",
    )
    .unwrap();
    // The plank's angle by get_rotation, and by the quaternion (a turn about
    // z alone is 2 atan2(z, w)), which is what Cascade had to work out itself
    std::fs::write(
        dir.join("scripts/probe.rhai"),
        "fn on_update() {\n\
         \x20   let plank = get_entity(\"plank\");\n\
         \x20   let r = get_rotation(plank);\n\
         \x20   let q = get_rotation_quat(plank);\n\
         \x20   let from_quat = 2.0 * atan(q.z, q.w) * 57.29577951308232;\n\
         \x20   test_assert(abs(r.z - from_quat) < 0.01, `z ${r.z} vs the quaternion's ${from_quat}`);\n\
         \x20   test_assert(abs(r.x) < 0.5 && abs(r.y) < 0.5, `about z alone: ${r}`);\n\
         \x20   test_log(\"rotation_z\", r.z);\n\
         \x20   test_log(\"from_quat_z\", from_quat);\n\
         }\n",
    )
    .unwrap();
    // Barely moved after three steps, on the limit by 2 s, and the scene's
    // Euler field (all get_rotation read before) still zero throughout
    std::fs::write(
        dir.join("game.input.txt"),
        "0.05 expect log rotation_z > -1\n\
         2.0 expect log rotation_z < -35\n\
         2.0 expect log rotation_z > -45\n\
         2.0 expect plank transform.rotation.z == 0\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "2.5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 4, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    assert_eq!(d["warnings"]["while_running"], 0, "{d:#}");
    let z = d["log"]["rotation_z"].as_f64().unwrap();
    assert!((-45.0..-35.0).contains(&z), "{d:#}");
}

/// #1761: a ball on a pedestal, launched by `set_velocity` at 0.5 s,
/// comes back down past the pedestal's top where ballistics says it does,
/// at 30 and at 144 frames a second alike; and a ball dropped from rest
/// reads g·t through `get_velocity`. The script finds the crossing between
/// two frames' positions, so the frame rate only changes where it samples.
const THROWER: &str = r#"
fn on_update() {
    let ball = get_entity("ball");
    let p = get_position(ball);
    if persist_get("launched") != true {
        if total_time() >= 0.5 {
            set_velocity(ball, 2.0, 6.0, 0.0);
            persist_set("launched", true);
            persist_set("x0", p.x);
            persist_set("y0", p.y);
        }
    } else if persist_get("landed") != true {
        let y0 = persist_get("y0");
        if p.y > y0 + 1.0 { persist_set("rose", true); }
        let py = persist_get("py");
        if persist_get("rose") == true && p.y < y0 && py >= y0 {
            let px = persist_get("px");
            let f = (py - y0) / (py - p.y);
            test_log("range", px + f * (p.x - px) - persist_get("x0"));
            persist_set("landed", true);
        }
    }
    persist_set("px", p.x);
    persist_set("py", p.y);
    if persist_get("timed") != true && total_time() >= 1.0 {
        test_log("drop_t", total_time());
        test_log("drop_vy", get_velocity(get_entity("drop")).y);
        persist_set("timed", true);
    }
}
"#;

fn thrown_ball_run(name: &str, frame_step: &str) -> Value {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Throw\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [40.0, 1.0, 40.0]\n\n\
         [entities.pedestal]\n[entities.pedestal.transform]\nposition = [0.0, 0.5, 0.0]\n\
         [entities.pedestal.rigidbody]\nbody_type = \"static\"\n\
         [entities.pedestal.collider]\nshape = \"box\"\nsize = [0.6, 1.0, 0.6]\n\n\
         [entities.ball]\n[entities.ball.transform]\nposition = [0.0, 1.3, 0.0]\n\
         [entities.ball.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.ball.collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\n\
         [entities.drop]\n[entities.drop.transform]\nposition = [30.0, 100.0, 0.0]\n\
         [entities.drop.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.drop.collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\n\
         [entities.thrower]\n[entities.thrower.script]\nsource = \"game.rhai\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), THROWER).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "2.4 expect persist landed == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "2.5", "--frame-step", frame_step]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    d
}

/// #1774: a ball dropped from rest, the fall and the world's gravity read
/// at 1 s; then `set_gravity(0, 0, 0)` and its velocity read twice, which
/// no pull changes between.
const MOON_DROP: &str = r#"
fn on_update() {
    let ball = get_entity("ball");
    if persist_get("timed") != true && total_time() >= 1.0 {
        test_log("t", total_time());
        test_log("fell", 100.0 - get_position(ball).y);
        test_log("g", get_gravity().y);
        set_gravity(0.0, 0.0, 0.0);
        persist_set("timed", true);
    }
    if persist_get("v1") != true && total_time() >= 1.5 {
        test_log("vy_at_1_5", get_velocity(ball).y);
        persist_set("v1", true);
    }
    if persist_get("v2") != true && total_time() >= 2.0 {
        test_log("vy_at_2", get_velocity(ball).y);
        test_log("g_after", get_gravity().y);
        persist_set("v2", true);
    }
}
"#;

/// A drop scene with `table` as its own lines and `manifest` as the
/// project's `flint.toml`, played for 2.2 s: its log.
fn moon_drop_run(name: &str, table: &str, manifest: &str) -> Value {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("flint.toml"), manifest).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        format!(
            "[scene]\nname = \"Drop\"\n\n{table}\n\
             [entities.ball]\n[entities.ball.transform]\nposition = [0.0, 100.0, 0.0]\n\
             [entities.ball.rigidbody]\nbody_type = \"dynamic\"\n\
             [entities.ball.collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\n\
             [entities.dropper]\n[entities.dropper.script]\nsource = \"game.rhai\"\n"
        ),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), MOON_DROP).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "2.1 expect persist v2 == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "2.2", "--strict"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    d["log"].clone()
}

/// The issue's done-when, through the player: a scene with
/// `[physics] gravity = [0, -1.62, 0]` drops a body 1.62/2 m in its first
/// second (0.8235 by Rapier's semi-implicit steps, within a step of the
/// read's time); the project's `[project.physics] gravity` is the fall
/// where the scene says none, and the scene's wins over it; and a script's
/// `set_gravity` holds from the next step.
#[test]
fn a_scene_on_the_moon_drops_a_body_0_81_m_in_its_first_second() {
    let moon_table = "[physics]\ngravity = [0, -1.62, 0]\n";
    let mars = "[project.physics]\ngravity = [0.0, -3.71, 0.0]\n";
    for (name, table, manifest, g) in [
        ("moon_scene", moon_table, "", -1.62),
        ("mars_project", "", mars, -3.71),
        ("moon_over_mars", moon_table, mars, -1.62),
        ("earth", "", "", -9.81),
    ] {
        let log = moon_drop_run(name, table, manifest);
        let t = log["t"].as_f64().unwrap();
        let fell = log["fell"].as_f64().unwrap();
        let read = log["g"].as_f64().unwrap();
        eprintln!("{name}: fell {fell:.4} m by t = {t:.4} s under {read}");
        assert!((read - g).abs() < 1e-5, "{name}: get_gravity {read}");
        // n steps of 1/60 fall g dt² n(n+1)/2; on_update reads after the
        // last frame's steps, about t * 60 of them
        let fits = [59.0, 60.0, 61.0]
            .iter()
            .any(|n: &f64| (fell + g * n * (n + 1.0) / 7200.0).abs() < 2e-3);
        assert!(fits, "{name}: fell {fell} m by {t} s under {g}");
        if name == "moon_scene" {
            assert!((fell - 0.81).abs() < 0.03, "about 1.62/2: {fell}");
        }
        let (v1, v2) = (
            log["vy_at_1_5"].as_f64().unwrap(),
            log["vy_at_2"].as_f64().unwrap(),
        );
        assert!(
            (v1 - v2).abs() < 1e-5,
            "{name}: no pull after set_gravity: {v1} then {v2}"
        );
        assert_eq!(log["g_after"].as_f64().unwrap(), 0.0, "{name}");
    }
}

#[test]
fn a_ball_launched_by_set_velocity_lands_where_ballistics_says_at_30_and_144_fps() {
    const G: f64 = 9.81;
    let (vx, vy) = (2.0, 6.0);
    let ballistic = vx * 2.0 * vy / G;
    // Rapier's semi-implicit step is the parabola launched at vy - g dt / 2,
    // which comes down one step (1/60 s) early: vx / 60 short, 3.3 cm here
    let mut ranges = Vec::new();
    for (name, step) in [("throw_30", "0.0333333"), ("throw_144", "0.00694444")] {
        let d = thrown_ball_run(name, step);
        let range = d["log"]["range"]
            .as_f64()
            .unwrap_or_else(|| panic!("{d:#}"));
        eprintln!("{name}: range {range:.4} m, ballistics {ballistic:.4} m");
        assert!(
            (range - ballistic).abs() < 0.05,
            "{name}: landed at {range} m, ballistics says {ballistic} m"
        );
        // A body falling from rest reads g·t, t the time its steps have
        // covered: on_update reads before this frame's steps, so after the
        // last frame's, n whole 1/60 s steps (n by the clock's rounding)
        let t = d["log"]["drop_t"].as_f64().unwrap();
        let v = d["log"]["drop_vy"].as_f64().unwrap();
        let frame: f64 = step.parse().unwrap();
        let n = ((t - frame) * 60.0 - 0.01).floor();
        let fits = [n, n + 1.0].iter().any(|n| (v + G * n / 60.0).abs() < 1e-3);
        assert!(fits, "{name}: {v} m/s at {t} s, after about {n} steps");
        ranges.push(range);
    }
    assert!(
        (ranges[0] - ranges[1]).abs() < 0.01,
        "30 and 144 fps land apart: {ranges:?}"
    );
}

/// #1773: a resting crate frozen (`kinematic`), lifted by its script and
/// let go (`dynamic`) falls from where it was left; and a falling ball
/// whose `gravity_scale` is written 0 stops gaining speed from the next
/// step. Both through `set_field` on the `rigidbody` table.
const FREEZER: &str = r#"
fn on_update() {
    let c = get_entity("crate");
    let b = get_entity("ball");
    let t = total_time();
    if persist_get("frozen") != true && t >= 1.0 {
        test_log("rest_y", get_position(c).y);
        set_field(c, "rigidbody", "body_type", "kinematic");
        persist_set("frozen", true);
    }
    if persist_get("lifted") != true && t >= 1.2 {
        set_position(c, 3.0, 4.0, 1.0);
        persist_set("lifted", true);
    }
    if persist_get("let_go") != true && t >= 2.0 {
        test_log("held_y", get_position(c).y);
        set_field(c, "rigidbody", "body_type", "dynamic");
        persist_set("let_go", true);
    }
    if persist_get("mid_fall") != true && t >= 2.25 {
        test_log("falling_y", get_position(c).y);
        persist_set("mid_fall", true);
    }
    if persist_get("landed") != true && t >= 3.5 {
        let p = get_position(c);
        test_log("landed_x", p.x);
        test_log("landed_y", p.y);
        test_log("landed_z", p.z);
        persist_set("landed", true);
    }
    if persist_get("weightless") != true && t >= 0.5 {
        test_log("vy_at_switch", get_velocity(b).y);
        set_field(b, "rigidbody", "gravity_scale", 0.0);
        persist_set("weightless", true);
    }
    if persist_get("drifted") != true && t >= 1.5 {
        test_log("vy_later", get_velocity(b).y);
        persist_set("drifted", true);
    }
}
"#;

#[test]
fn a_crate_frozen_lifted_and_let_go_falls_from_where_it_was_left() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("freeze");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Freeze\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [40.0, 1.0, 40.0]\n\n\
         [entities.crate]\n[entities.crate.transform]\nposition = [0.0, 0.5, 0.0]\n\
         [entities.crate.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.crate.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\n\
         [entities.ball]\n[entities.ball.transform]\nposition = [-10.0, 100.0, 0.0]\n\
         [entities.ball.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.ball.collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), FREEZER).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "3.8 expect persist landed == true\n3.8 expect persist drifted == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "4.0"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    let log = |k: &str| {
        d["log"][k]
            .as_f64()
            .unwrap_or_else(|| panic!("no {k}: {d:#}"))
    };
    eprintln!("{:#}", d["log"]);
    assert!((log("rest_y") - 0.5).abs() < 0.02, "resting: {d:#}");
    assert!((log("held_y") - 4.0).abs() < 1e-3, "held in the air: {d:#}");
    let falling = log("falling_y");
    assert!(falling < 3.9 && falling > 3.0, "falling from 4 m: {d:#}");
    assert!((log("landed_x") - 3.0).abs() < 0.02, "{d:#}");
    assert!((log("landed_z") - 1.0).abs() < 0.02, "{d:#}");
    assert!((log("landed_y") - 0.5).abs() < 0.02, "on the floor: {d:#}");
    // Weightless from the next step: the speed it had, a second later
    let (v0, v1) = (log("vy_at_switch"), log("vy_later"));
    assert!(v0 < -4.0, "falling when switched: {d:#}");
    assert!((v1 - v0).abs() < 0.2, "{v0} m/s then {v1} m/s: {d:#}");
}

/// #1650: a script moves dynamic bodies. A ball dropped onto the floor is
/// respawned at 1 s, 6 m up and 4 m over, at rest (`set_position` and
/// `set_velocity`); a crate is pinned 5 m up every frame for 2 s (FlintKart's
/// respawn hold), then let go. Each falls from where it was put.
const RESPAWNER: &str = r#"
fn on_update() {
    let ball = get_entity("ball");
    let pinned = get_entity("pinned");
    let t = total_time();
    // Where the steps left it, before this frame's pin
    if persist_get("held") != true && t >= 1.9 {
        test_log("held_y", get_position(pinned).y);
        persist_set("held", true);
    }
    if t < 2.0 {
        set_position(pinned, -3.0, 5.0, 0.0);
        set_velocity(pinned, 0.0, 0.0, 0.0);
    }
    if persist_get("placed") != true {
        if t >= 1.0 {
            test_log("rest_y", get_position(ball).y);
            set_position(ball, 4.0, 6.0, 0.0);
            set_velocity(ball, 0.0, 0.0, 0.0);
            set_angular_velocity(ball, 0.0, 0.0, 0.0);
            persist_set("placed", true);
        }
    } else if persist_get("after") != true {
        let p = get_position(ball);
        test_log("after_x", p.x);
        test_log("after_y", p.y);
        test_log("after_vy", get_velocity(ball).y);
        persist_set("after", true);
    }
    if persist_get("ended") != true && t >= 3.8 {
        let b = get_position(ball);
        let c = get_position(pinned);
        test_log("ball_x", b.x);
        test_log("ball_y", b.y);
        test_log("pinned_x", c.x);
        test_log("pinned_y", c.y);
        persist_set("ended", true);
    }
}
"#;

#[test]
fn a_script_respawns_a_ball_and_pins_a_crate_in_the_air() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("respawn");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Respawn\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [40.0, 1.0, 40.0]\n\n\
         [entities.ball]\n[entities.ball.transform]\nposition = [0.0, 2.0, 0.0]\n\
         [entities.ball.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.ball.collider]\nshape = \"sphere\"\nsize = [0.5, 0.5, 0.5]\n\n\
         [entities.pinned]\n[entities.pinned.transform]\nposition = [-3.0, 0.5, 0.0]\n\
         [entities.pinned.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.pinned.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\n\
         [entities.director]\n[entities.director.script]\nsource = \"game.rhai\"\n",
    )
    .unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), RESPAWNER).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "3.9 expect persist after == true\n3.9 expect persist ended == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "4.0"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    let log = |k: &str| {
        d["log"][k]
            .as_f64()
            .unwrap_or_else(|| panic!("no {k}: {d:#}"))
    };
    assert!((log("rest_y") - 0.25).abs() < 0.02, "on the floor: {d:#}");
    // The frame after: where it was put, a step or two's fall from rest
    assert!((log("after_x") - 4.0).abs() < 1e-3, "{d:#}");
    let y = log("after_y");
    assert!(y < 6.0 && y > 5.98, "6 m up, just let go: {d:#}");
    assert!(
        log("after_vy") > -0.5,
        "from rest, not the fall's speed: {d:#}"
    );
    // Pinned against gravity for two seconds
    assert!((log("held_y") - 5.0).abs() < 0.01, "held at 5 m: {d:#}");
    // Then each falls from where it was put, to the floor below
    assert!((log("ball_x") - 4.0).abs() < 0.02, "{d:#}");
    assert!((log("ball_y") - 0.25).abs() < 0.02, "{d:#}");
    assert!((log("pinned_x") + 3.0).abs() < 0.02, "{d:#}");
    assert!((log("pinned_y") - 0.5).abs() < 0.02, "{d:#}");
}

/// #1772: a pad's `on_collision(other, contact)` reads how hard a ball hit
/// it. Two 1 kg balls fall onto two pads, one from 0.5 m and one from 2 m;
/// each pad logs the first hit's impulse and where and which way it was
/// pushed. The bell's old one-argument `on_collision(other)` still rings.
const PAD: &str = r#"
fn on_collision(other, contact) {
    let me = entity_name(self_entity());
    if persist_get(me) != true {
        persist_set(me, true);
        test_log(me + "_impulse", contact.impulse);
        test_log(me + "_ny", contact.ny);
        test_log(me + "_x", contact.x);
        test_log(me + "_y", contact.y);
        test_log(me + "_by", entity_name(other));
    }
}
"#;

const BELL: &str = r#"
fn on_collision(other) {
    persist_set("bell", true);
}
"#;

#[test]
fn a_pad_reads_a_harder_hit_from_a_higher_drop() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("contact_impulse");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let pad = |name: &str, x: f32| {
        format!(
            "[entities.{name}]\n[entities.{name}.transform]\nposition = [{x}, -0.5, 0.0]\n\
             [entities.{name}.rigidbody]\nbody_type = \"static\"\n\
             [entities.{name}.collider]\nshape = \"box\"\nsize = [2.0, 1.0, 2.0]\n\
             [entities.{name}.script]\nsource = \"pad.rhai\"\n\n"
        )
    };
    // A ball's bottom `h` over its pad: its centre is h + 0.1
    let ball = |name: &str, x: f32, h: f32| {
        format!(
            "[entities.{name}]\n[entities.{name}.transform]\nposition = [{x}, {}, 0.0]\n\
             [entities.{name}.rigidbody]\nbody_type = \"dynamic\"\nmass = 1.0\n\
             [entities.{name}.collider]\nshape = \"sphere\"\nsize = [0.2, 0.2, 0.2]\n\n",
            h + 0.1
        )
    };
    let scene = format!(
        "[scene]\nname = \"Pads\"\n\n{}{}{}{}{}\
         [entities.bell]\n[entities.bell.transform]\nposition = [8.0, -0.5, 0.0]\n\
         [entities.bell.rigidbody]\nbody_type = \"static\"\n\
         [entities.bell.collider]\nshape = \"box\"\nsize = [2.0, 1.0, 2.0]\n\
         [entities.bell.script]\nsource = \"bell.rhai\"\n",
        pad("low_pad", 0.0),
        pad("high_pad", 4.0),
        ball("low_ball", 0.0, 0.5),
        ball("high_ball", 4.0, 2.0),
        ball("bell_ball", 8.0, 0.3),
    );
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("scripts/pad.rhai"), PAD).unwrap();
    std::fs::write(dir.join("scripts/bell.rhai"), BELL).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "1.5 expect persist high_pad == true\n\
         1.5 expect persist low_pad == true\n\
         1.5 expect persist bell == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "1.6", "--frame-step", "0.0166667"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    let log = &d["log"];
    let f = |k: &str| log[k].as_f64().unwrap_or_else(|| panic!("no {k}: {d:#}"));
    let (low, high) = (f("low_pad_impulse"), f("high_pad_impulse"));
    eprintln!("low pad {low:.3} N s, high pad {high:.3} N s");
    // Twice the speed from four times the height: about m v, 3.1 and 6.3
    assert!(high > 1.7 * low, "high {high}, low {low}");
    assert!(
        (low - 3.13).abs() < 0.4 && (high - 6.26).abs() < 0.7,
        "{low} {high}"
    );
    // Each pad is pushed down, away from the ball, where the ball landed
    for pad in ["low_pad", "high_pad"] {
        assert!((f(&format!("{pad}_ny")) + 1.0).abs() < 1e-3, "{d:#}");
        assert!(f(&format!("{pad}_y")).abs() < 0.05, "{d:#}");
    }
    assert!((f("high_pad_x") - 4.0).abs() < 1e-3, "{d:#}");
    assert_eq!(log["high_pad_by"], "high_ball", "{d:#}");
}

/// #1820's third box: a playtest that sweeps a stick through an `axis2d`
/// action, and pulls a curved trigger, writes the same bytes twice. Every
/// frame's push is kept in the store, so the two reports differ if any
/// frame read the stick differently.
#[test]
fn a_stick_sweep_replays_byte_identical() {
    let dir = project(
        "stick-sweep",
        "fn on_update() {\n\
         \x20   let v = action_vec2(\"lean\");\n\
         \x20   let sweep = persist_get(\"sweep\");\n\
         \x20   if sweep == () { sweep = []; }\n\
         \x20   if v.x != 0.0 || v.y != 0.0 { sweep.push([v.x, v.y]); }\n\
         \x20   persist_set(\"sweep\", sweep);\n\
         \x20   test_log(\"edge\", action_value(\"edge\"));\n\
         }\n",
        "0.5 stick LeftStick 0.95 0\n\
         0.5 stick LeftStick 0 0.95 1\n\
         1.5 stick LeftStick -0.95 0 1\n\
         2.5 pull RightTrigger2 0.5\n\
         2.6 expect log edge == 0.25\n",
    );
    std::fs::write(
        dir.join("stick.input.toml"),
        "version = 1\n\
         [actions.lean]\nkind = \"axis2d\"\n\
         bindings = [{ type = \"gamepad_stick\", stick = \"LeftStick\" }]\n\
         [actions.edge]\nkind = \"axis1d\"\n\
         bindings = [{ type = \"gamepad_button\", button = \"RightTrigger2\", curve = 2.0 }]\n",
    )
    .unwrap();
    let scene = std::fs::read_to_string(dir.join("game.scene.toml")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        scene.replace(
            "name = \"Game\"\n",
            "name = \"Game\"\ninput_config = \"stick.input.toml\"\n",
        ),
    )
    .unwrap();

    let mut reports = Vec::new();
    for n in 0..2 {
        let report = dir.join(format!("run{n}.json"));
        let report_arg = report.to_string_lossy().into_owned();
        let (out, d) = playtest(&dir, &["--exit-after", "3", "--report", &report_arg]);
        assert!(out.status.success(), "{d:#}");
        if n == 0 {
            let sweep = d["persist"]["sweep"]
                .as_array()
                .unwrap_or_else(|| panic!("the sweep is kept: {d:#}"));
            // From 0.5 s to 2.5 s at 60 frames a second, every frame pushed
            assert!(sweep.len() >= 115, "{} frames pushed", sweep.len());
            let at = |i: usize| {
                let p = sweep[i].as_array().unwrap();
                (p[0].as_f64().unwrap(), p[1].as_f64().unwrap())
            };
            // The sweep starts along +x (its first frame already a step
            // into the glide) and ends past the outer edge along -x, full
            let (x, y) = at(0);
            assert!(x > 0.95 && (0.0..0.05).contains(&y), "({x}, {y})");
            let (x, y) = at(sweep.len() - 1);
            assert!((x + 1.0).abs() < 1e-5 && y.abs() < 1e-5, "({x}, {y})");
            // And the angle only ever turns one way through the sweep
            let angles: Vec<f64> = (0..sweep.len()).map(|i| at(i).1.atan2(at(i).0)).collect();
            assert!(angles.windows(2).all(|w| w[1] >= w[0] - 1e-9), "{angles:?}");
        }
        reports.push(std::fs::read(&report).unwrap());
    }
    assert!(
        reports[0] == reports[1],
        "two runs differ:\n{}\n---\n{}",
        String::from_utf8_lossy(&reports[0]),
        String::from_utf8_lossy(&reports[1])
    );
}

/// #1777: a barrel a script spawns mid-run with `model.asset` and a dynamic
/// `convex` collider rests on its hull, as the scene's own barrel does. The
/// scene's read (`scene_read`) asks only about the entities the scene file
/// has, so before this the spawned one was a box of its `size`: 1 m here,
/// scaled by 0.2, which rests 0.10 m above the slab against the hull's
/// 0.19 (the fixture barrel is 1.93 m tall at scale 1).
const BARREL_DROPPER: &str = r#"
let dropped = false;
fn on_update() {
    if dropped || total_time() < 0.5 { return; }
    dropped = true;
    let id = spawn_entity("thrown");
    set_field(id, "transform", "position", [0.0, 3.0, 0.0]);
    set_field(id, "transform", "scale", [0.2, 0.2, 0.2]);
    set_field(id, "model", "asset", "barrel");
    set_field(id, "rigidbody", "body_type", "dynamic");
    set_field(id, "collider", "shape", "convex");
    set_field(id, "collider", "size", [1.0, 1.0, 1.0]);
}
"#;

#[test]
fn a_barrel_a_script_spawns_rests_on_its_convex_hull() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("spawned-barrel");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/scenes/models/barrel.glb"),
        dir.join("models/barrel.glb"),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/dropper.rhai"), BARREL_DROPPER).unwrap();
    // A slab with its top at y = 0.5, the scene's own barrel at x = 4 (the
    // one the scene's read hands over), and the script that drops another
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Barrels\"\n\n\
         [entities.slab]\n[entities.slab.transform]\nscale = [12.0, 1.0, 6.0]\n\
         [entities.slab.rigidbody]\nbody_type = \"static\"\n\
         [entities.slab.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\n\
         [entities.placed]\n[entities.placed.transform]\nposition = [4.0, 3.0, 0.0]\n\
         scale = [0.2, 0.2, 0.2]\n\
         [entities.placed.model]\nasset = \"barrel\"\n\
         [entities.placed.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.placed.collider]\nshape = \"convex\"\nsize = [1.0, 1.0, 1.0]\n\n\
         [entities.dropper]\n[entities.dropper.script]\nsource = \"dropper.rhai\"\n",
    )
    .unwrap();
    // On its hull each rests near 0.5 + 0.193 = 0.69; as a box, 0.60
    std::fs::write(
        dir.join("game.input.txt"),
        "0.4 expect no entities where transform.position.y < -100\n\
         3.5 expect placed transform.position.y > 0.66\n\
         3.5 expect placed transform.position.y < 0.72\n\
         3.5 expect thrown transform.position.y > 0.66\n\
         3.5 expect thrown transform.position.y < 0.72\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "4.0"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 5, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    // Neither barrel fell back to its box
    let said = d["warnings"]["messages"].to_string();
    assert!(!said.contains("no triangles"), "{said}");
}

/// #1667: no `character_controller` anywhere. The rider a script drives is
/// the player because it says so in `on_init`; a door 1 m ahead of it and a
/// decoy at the origin both answer `on_interact`, and only the door is near.
const RIDER: &str = r#"
fn on_init() {
    set_player(self_entity());
    let near = find_nearest_interactable();
    test_log("near_at_init", if near == () { "nothing" } else { near.prompt_text });
    test_assert(player() == self_entity(), "player() reads it back");
}
fn on_update() {
    if is_action_pressed("move_right") {
        let p = get_position(self_entity());
        set_position(self_entity(), p.x + 4.0 * delta_time(), p.y, p.z);
    }
    let near = find_nearest_interactable();
    test_log("near", if near == () { "nothing" } else { near.prompt_text });
    if total_time() > 4.0 { set_player(()); }
}
"#;

const ANSWERS: &str = r#"
fn on_interact() {
    let n = persist_get("answered_" + entity_name(self_entity()));
    persist_set("answered_" + entity_name(self_entity()), if n == () { 1 } else { n + 1 });
}
"#;

#[test]
fn a_scripts_own_player_is_who_the_interactables_measure_from() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("set-player");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("scripts/rider.rhai"), RIDER).unwrap();
    std::fs::write(dir.join("scripts/answers.rhai"), ANSWERS).unwrap();
    let door = |name: &str, x: f32| {
        format!(
            "[entities.{name}]\n[entities.{name}.transform]\nposition = [{x:.1}, 0.0, 0.0]\n\
             [entities.{name}.interactable]\nrange = 2.0\nprompt_text = \"{name}\"\n\
             [entities.{name}.script]\nsource = \"answers.rhai\"\n\n"
        )
    };
    std::fs::write(
        dir.join("game.scene.toml"),
        format!(
            "[scene]\nname = \"Ride\"\n\n\
             [entities.rider]\n[entities.rider.transform]\nposition = [10.0, 0.0, 0.0]\n\
             [entities.rider.script]\nsource = \"rider.rhai\"\n\n{}{}{}",
            door("decoy", 0.0),
            door("door", 11.0),
            door("gate", 18.0),
        ),
    )
    .unwrap();
    // The door from where it starts; the gate after a ride of 8 m; nothing
    // once the script says there is no player
    std::fs::write(
        dir.join("game.input.txt"),
        "0.0 expect log near_at_init == 'door'\n\
         0.2 tap KeyE\n\
         0.5 expect persist answered_door == 1\n\
         0.5 expect log near == 'door'\n\
         1.0 down KeyD\n\
         3.0 up KeyD\n\
         3.2 expect log near == 'gate'\n\
         3.2 tap KeyE\n\
         3.5 expect persist answered_gate == 1\n\
         4.2 expect log near == 'nothing'\n\
         4.2 tap KeyE\n\
         4.5 expect persist answered_gate == 1\n\
         4.5 expect persist answered_door == 1\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 8, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    assert!(
        d["persist"]["answered_decoy"].is_null(),
        "the decoy at the origin is near nobody: {d:#}"
    );
}

/// #2315's done-when: `--set <entity>.<component>.<field>=v` stages the run
/// as `flint render --set` stages a picture. The field is in the world
/// before any script starts, so `on_init` reads it and the input script's
/// first check sees it; the scene file is as written, and a run without the
/// flag starts where the file says.
#[test]
fn set_stages_a_field_that_on_init_reads() {
    let dir = project(
        "set-field",
        "fn on_init() {\n\
         \x20   let c = get_entity(\"crate\");\n\
         \x20   test_log(\"at_init\", get_field(c, \"counter\", \"value\"));\n\
         \x20   test_log(\"x_at_init\", get_position(c).x);\n\
         }\n\
         fn on_update() { }\n",
        "0.0 expect crate counter.value == 7\n0.0 expect log at_init == 7\n",
    );
    let scene = std::fs::read(dir.join("game.scene.toml")).unwrap();
    let (out, d) = playtest(
        &dir,
        &[
            "--set",
            "crate.counter.value=7",
            "--set",
            "crate.transform.position=-2,1,0",
            "--exit-after",
            "0.5",
            "--dump",
            "crate",
        ],
    );
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["log"]["at_init"], 7, "{d:#}");
    assert_eq!(d["log"]["x_at_init"], -2.0, "{d:#}");
    assert_eq!(d["entities"]["crate"]["counter"]["value"], 7, "{d:#}");
    assert!(d["checks"]
        .as_array()
        .unwrap()
        .iter()
        .all(|c| c["passed"] == true));
    assert_eq!(std::fs::read(dir.join("game.scene.toml")).unwrap(), scene);

    // Unstaged, the run starts from the file and the checks say so
    let (out, d) = playtest(&dir, &["--exit-after", "0.5"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["log"]["at_init"], 0, "{d:#}");
}

/// A `--set` naming what the scene hasn't is the run's start failure,
/// naming what it has, as `flint render --set` names it; a style key is
/// read against the styles, and a key of no family is clap's refusal
#[test]
fn a_set_the_scene_cannot_take_fails_the_start_naming_what_is_there() {
    let dir = project("set-miss", "fn on_update() { }\n", "");
    let (out, d) = playtest(&dir, &["--set", "crat.counter.value=7"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "start_failed");
    assert_eq!(kinds(&d), ["start"]);
    let message = d["failures"][0]["message"].as_str().unwrap();
    assert!(
        message.contains("--set crat.counter.value=7: no entity 'crat'"),
        "{message}"
    );
    assert!(message.contains("crate"), "names the scene's: {message}");

    let (out, d) = playtest(&dir, &["--set", "crate.counter.valu=7"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    let message = d["failures"][0]["message"].as_str().unwrap();
    assert!(message.contains("no field `valu`"), "{message}");

    let (out, d) = playtest(&dir, &["--set", "invert.no_such_key=1"]);
    assert_eq!(out.status.code(), Some(1), "{d:#}");
    assert_eq!(d["ended"], "start_failed");
    let message = d["failures"][0]["message"].as_str().unwrap();
    assert!(message.contains("--set invert.no_such_key=1"), "{message}");

    let schemas = schemas();
    let out = flint(
        &dir,
        &[
            "playtest",
            "game.scene.toml",
            "--schemas",
            &schemas,
            "--set",
            "post.no_such_key=1",
        ],
    );
    assert_eq!(out.status.code(), Some(2));
    assert!(
        String::from_utf8_lossy(&out.stderr).contains("post.no_such_key is no [post_process] key"),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
}

/// #2348: a blast among crates that fell onto a floor, asked twice a run
/// through `overlap_sphere` (a trigger zone only with `sensors: true`) and
/// a bolt's `sphere_cast`. The scene lists the crates out of name order;
/// the answers come in name order, the same on every run.
const BLAST: &str = r#"
fn names(ids) { ids.map(|id| entity_name(id)) }

fn on_update() {
    if persist_get("asked") != true && total_time() >= 1.0 {
        test_log("blast", names(overlap_sphere(0.0, 0.5, 0.0, 2.5)));
        test_log("blast_sensors", names(overlap_sphere(0.0, 0.5, 0.0, 2.5, #{sensors: true})));
        test_log("room", names(overlap_box(8.0, 0.5, 0.0, 0.4, 0.4, 0.4)));
        let bolt = sphere_cast(-6.0, 0.5, 0.0, 1.0, 0.0, 0.0, 20.0, 0.3);
        test_log("bolt", entity_name(bolt.entity));
        test_log("bolt_distance", bolt.distance);
        persist_set("asked", true);
    }
}
"#;

fn blast_run(name: &str) -> Value {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let mut scene = String::from(
        "[scene]\nname = \"Blast\"\n\n\
         [entities.floor]\n[entities.floor.transform]\nposition = [0.0, -0.5, 0.0]\n\
         [entities.floor.rigidbody]\nbody_type = \"static\"\n\
         [entities.floor.collider]\nshape = \"box\"\nsize = [40.0, 1.0, 40.0]\n\n\
         [entities.zone]\n[entities.zone.transform]\nposition = [0.0, 2.0, 0.0]\n\
         [entities.zone.rigidbody]\nbody_type = \"static\"\n\
         [entities.zone.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\nis_sensor = true\n\n\
         [entities.blaster]\n[entities.blaster.script]\nsource = \"game.rhai\"\n\n",
    );
    for (crate_, x, z) in [
        ("zulu", 1.5, 0.0),
        ("mike", 0.0, 1.5),
        ("kilo", 8.0, 0.0),
        ("alpha", -1.5, 0.0),
    ] {
        scene += &format!(
            "[entities.{crate_}]\n[entities.{crate_}.transform]\nposition = [{x}, 1.5, {z}]\n\
             [entities.{crate_}.rigidbody]\nbody_type = \"dynamic\"\n\
             [entities.{crate_}.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\n"
        );
    }
    std::fs::write(dir.join("game.scene.toml"), scene).unwrap();
    std::fs::write(dir.join("scripts/game.rhai"), BLAST).unwrap();
    std::fs::write(
        dir.join("game.input.txt"),
        "1.4 expect persist asked == true\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "1.5"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
    d["log"].clone()
}

#[test]
fn a_blasts_overlaps_come_in_name_order_on_every_run() {
    let first = blast_run("blast_1");
    let names = |key: &str| -> Vec<String> {
        first[key]
            .as_array()
            .unwrap_or_else(|| panic!("{key}: {first:#}"))
            .iter()
            .map(|v| v.as_str().unwrap().to_string())
            .collect()
    };
    assert_eq!(names("blast"), ["alpha", "floor", "mike", "zulu"]);
    assert_eq!(
        names("blast_sensors"),
        ["alpha", "floor", "mike", "zone", "zulu"]
    );
    assert_eq!(names("room"), ["kilo"]);
    assert_eq!(first["bolt"].as_str(), Some("alpha"), "{first:#}");
    let d = first["bolt_distance"].as_f64().unwrap();
    assert!((d - 3.7).abs() < 0.05, "the crate's face is 3.7 m on: {d}");
    for run in ["blast_2", "blast_3"] {
        assert_eq!(blast_run(run), first, "{run}");
    }
}

/// #2347: a script spawns a prefab at run time. `first` is dropped on the
/// floor at the first frame, its body falling from its first step and
/// resting on the ground, its own script's `on_init` and `on_update`
/// counted on it; then a crate every 0.1 s from 0.5 s, each despawned ten
/// spawns later (`crate#k` takes `crate#(k-10)` away), so ten live at once
/// whatever the count spawned, each one's `on_init` counted in the store.
/// Two runs say the same bytes.
#[test]
fn a_spawned_prefab_falls_runs_its_script_and_goes_with_its_despawn() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_cli")
        .join("spawn-prefab");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::create_dir_all(dir.join("prefabs")).unwrap();
    std::fs::write(
        dir.join("game.scene.toml"),
        "[scene]\nname = \"Spawns\"\n\n\
         [entities.ground]\n[entities.ground.transform]\nposition = [0.0, 0.0, 0.0]\n\
         [entities.ground.rigidbody]\nbody_type = \"static\"\n\
         [entities.ground.collider]\nshape = \"box\"\nsize = [20.0, 1.0, 20.0]\n\n\
         [entities.director]\n[entities.director.spawner]\nspawned = 0\nnext = 0.5\n\
         [entities.director.script]\nsource = \"spawner.rhai\"\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("prefabs/crate.prefab.toml"),
        "[prefab]\nname = \"crate\"\n\n\
         [entities.body]\n[entities.body.transform]\nposition = [0.0, 0.0, 0.0]\n\
         [entities.body.rigidbody]\nbody_type = \"dynamic\"\n\
         [entities.body.collider]\nshape = \"box\"\nsize = [1.0, 1.0, 1.0]\n\
         [entities.body.script]\nsource = \"crate.rhai\"\n\
         [entities.body.probe]\ninits = 0\nupdates = 0\n\n\
         [entities.lid]\nparent = \"body\"\n\
         [entities.lid.transform]\nposition = [0.0, 0.6, 0.0]\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/crate.rhai"),
        "fn on_init() {\n\
         \x20   set_field(self_entity(), \"probe\", \"inits\", 1);\n\
         \x20   persist_set(\"inits\", (persist_get(\"inits\") ?? 0) + 1);\n\
         }\n\
         fn on_update() {\n\
         \x20   let me = self_entity();\n\
         \x20   set_field(me, \"probe\", \"updates\", get_field(me, \"probe\", \"updates\") + 1);\n\
         }\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("scripts/spawner.rhai"),
        "fn on_init() { preload_prefab(\"crate\"); }\n\
         fn on_update() {\n\
         \x20   let me = self_entity();\n\
         \x20   if get_entity(\"first\") == -1 && total_time() < 0.5 {\n\
         \x20       spawn_prefab(\"crate\", #{ position: [0.0, 5.0, 0.0], name: \"first\" });\n\
         \x20   }\n\
         \x20   let next = get_field(me, \"spawner\", \"next\");\n\
         \x20   if total_time() >= next {\n\
         \x20       let k = get_field(me, \"spawner\", \"spawned\") + 1;\n\
         \x20       let id = spawn_prefab(\"crate\", (k % 9) - 4.0, 5.0, 3.0);\n\
         \x20       test_assert(entity_name(id) == \"crate#\" + k, \"named in order\");\n\
         \x20       if k > 10 { despawn_entity(get_entity(\"crate#\" + (k - 10))); }\n\
         \x20       set_field(me, \"spawner\", \"spawned\", k);\n\
         \x20       set_field(me, \"spawner\", \"next\", next + 0.1);\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    // The crate's half height is 0.5 on the ground's top at 0.5: it rests
    // at 1. By 3.4 s, `first` and 29 spawns or so have run `on_init`.
    std::fs::write(
        dir.join("game.input.txt"),
        "0.1 expect first transform.position.y < 4.99\n\
         0.1 expect first_lid transform.position.y > 0.59\n\
         2.5 expect first transform.position.y > 0.95\n\
         2.5 expect first transform.position.y < 1.05\n\
         2.5 expect first probe.inits == 1\n\
         2.5 expect first probe.updates > 100\n\
         3.4 expect 11 entities where probe.updates >= 0\n\
         3.4 expect no entities where transform.position.y < 0\n\
         3.4 expect persist inits >= 25\n",
    )
    .unwrap();
    let (out, d) = playtest(&dir, &["--exit-after", "3.5"]);
    assert!(out.status.success(), "{d:#}");
    let checks = d["checks"].as_array().unwrap();
    assert_eq!(checks.len(), 9, "{d:#}");
    assert!(checks.iter().all(|c| c["passed"] == true), "{d:#}");
    assert_eq!(
        d["script_errors"].as_array().map_or(0, Vec::len),
        0,
        "{d:#}"
    );
    let (again, _) = playtest(&dir, &["--exit-after", "3.5"]);
    assert_eq!(out.stdout, again.stdout, "two runs say the same bytes");
}
