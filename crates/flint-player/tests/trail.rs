//! #2345, the player's half: a streamed chunk's trails leave with it.
//!
//! A chunk holds a comet with a kept trail (`keep = true`: its ribbon never
//! fades). The scene's probe loads the chunk at 0.5 s, reads the points the
//! trails hold at 2 s and unloads the chunk, then reads them again at
//! 2.5 s: none, though nothing of a kept ribbon would ever fade.
//!
//! It plays through `flint_player::playtest`, the player's own frame loop:
//! the trail is the `trail` package's crate, which the launcher lists, so
//! the test asks the run's registry for it and passes over a build without.

use flint_player::{playtest, PlaytestOptions};
use std::path::PathBuf;

const SCENE: &str = r#"
[scene]
name = "Trail playtest"

[entities.probe.script]
source = "probe.rhai"
"#;

const CHUNK: &str = r#"
[scene]
name = "comet chunk"

[entities.comet.transform]
position = [4.0, 1.0, 0.0]
[entities.comet.trail]
keep = true
[entities.comet.script]
source = "comet.rhai"
"#;

const PROBE: &str = r#"
fn on_update() {
    let t = total_time();
    if t >= 0.5 && !persist_has("loaded") {
        persist_set("loaded", true);
        load_chunk("comet.chunk.toml", 0.0, 0.0, "sky");
    }
    if t >= 2.0 && !persist_has("unloaded") {
        persist_set("unloaded", true);
        test_log("held", trail_points());
        unload_chunk("sky");
    }
    if t >= 2.5 && !persist_has("read") {
        persist_set("read", true);
        test_log("after", trail_points());
    }
}
"#;

const COMET: &str = r#"
fn on_update() {
    let t = total_time();
    set_position(self_entity(), cos(t * 3.0) * 4.0, 1.0, sin(t * 3.0) * 4.0);
}
"#;

/// The test's own project: the scene, the chunk, the scripts, and the
/// checkout's schemas (which bring every package's, the trail's too).
#[allow(clippy::disallowed_methods)] // a test writes its own project
fn project() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("flint_2345_trail_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schemas = schemas.to_string_lossy().replace('\\', "/");
    std::fs::write(
        dir.join("flint.toml"),
        format!("[project]\nschemas = [\"{schemas}\"]\n"),
    )
    .unwrap();
    std::fs::write(dir.join("comet.chunk.toml"), CHUNK).unwrap();
    std::fs::write(dir.join("scripts/probe.rhai"), PROBE).unwrap();
    std::fs::write(dir.join("scripts/comet.rhai"), COMET).unwrap();
    let scene = dir.join("trail.scene.toml");
    std::fs::write(&scene, SCENE).unwrap();
    (dir, scene)
}

#[test]
fn a_chunks_kept_trail_leaves_with_the_chunk() {
    if !flint_player::packages::registry().has("trail") {
        eprintln!("skipped: this build's launcher has no trail package");
        return;
    }
    let (dir, scene) = project();
    let mut options = PlaytestOptions::new(scene.to_string_lossy());
    options.frame_step = 1.0 / 60.0;
    options.exit_after = Some(3.0);
    let report = playtest(&options);
    assert!(report.passed, "the run passes: {:#?}", report.failures);
    assert!(
        report.script_errors.is_empty(),
        "{:#?}",
        report.script_errors
    );
    let log = &report.log;
    let held = log["held"].as_i64().unwrap_or_else(|| panic!("{log:#?}"));
    assert!(held > 10, "the comet laid its ribbon: {log:#?}");
    assert_eq!(log["after"], 0, "and it left with its chunk: {log:#?}");
    let _ = std::fs::remove_dir_all(dir);
}
