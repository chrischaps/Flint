//! Each scene subsystem is the name its builder registered (#2204).
//!
//! One scene wakes every builder of the run's stock list: the kernel's
//! `field` and the test toy, every package's that builds in any scene, and
//! those that need their own component or table (cave, first-person,
//! living, music, vehicle, flight). `subsystem::build_for_scene` holds each built
//! subsystem to its builder's name and panics in a debug build on one that
//! differs, so a mismatch fails here; the test then asks that no named
//! builder went unwoken, so a package added later without a line in the
//! scene fails too, naming it.

use super::playtest::{start, PlaytestOptions};
use std::collections::BTreeSet;
use std::path::PathBuf;

const RECIPE: &str =
    include_str!("../../../../packages/cave/goldens/scenes/caves/grotto.cave.toml");

const SUITE: &str = r#"
schema_version = 0
[suite]
id = "names"
title = "Names"
[audio]
sample_rate = 8000
[[tempo]]
sample = 0
bpm = 120.0
time_signature = [4, 4]
[[sections]]
name = "a"
start_sample = 0
[buses.pad]
file = "music/pad.wav"
"#;

/// A line for each builder that waits for something of its own; the rest
/// build in every scene.
const SCENE: &str = r#"
[scene]
name = "Every subsystem"

[field.weather]
keys = { wind = { min = 0, default = 1 } }

[toy]

[wooze]
step = 0.5

[entities.bench.transform]
position = [4.0, 0.0, 0.0]
[entities.bench.shallow_wooze]
amplitude = 0.05

[entities.cavern.cave]
recipe = "caves/grotto.cave.toml"

[entities.band.music_session]
manifest = "music/names.suite.toml"

[entities.ground.transform]
position = [0.0, -0.5, 0.0]
[entities.ground.rigidbody]
body_type = "static"
[entities.ground.collider]
shape = "box"
size = [100.0, 1.0, 100.0]

[entities.player.transform]
position = [0.0, 1.0, 0.0]
[entities.player.rigidbody]
body_type = "kinematic"
[entities.player.collider]
shape = "capsule"
size = [0.6, 1.8, 0.6]
[entities.player.character_controller]
move_speed = 5.0

[entities.kart.transform]
position = [10.0, 0.7, 0.0]
[entities.kart.rigidbody]
body_type = "dynamic"
[entities.kart.collider]
shape = "box"
size = [1.2, 0.5, 2.0]
[entities.kart.vehicle]
top_speed = 22.0

[entities.craft.transform]
position = [-10.0, 20.0, 0.0]
[entities.craft.rigidbody]
body_type = "dynamic"
gravity_scale = 0.0
[entities.craft.collider]
shape = "box"
size = [2.0, 0.6, 3.0]
[entities.craft.flight_controller]
auto_level = 0.0
"#;

/// A second of quiet tone, 32-bit float stereo as flint-music writes them.
fn write_wav(path: &std::path::Path) {
    let spec = hound::WavSpec {
        channels: 2,
        sample_rate: 8000,
        bits_per_sample: 32,
        sample_format: hound::SampleFormat::Float,
    };
    let mut writer = hound::WavWriter::create(path, spec).unwrap();
    for _ in 0..2 * 8000 {
        writer.write_sample(0.1f32).unwrap();
    }
    writer.finalize().unwrap();
}

/// The test's own project: the scene, the recipe, the suite and its stem,
/// and the checkout's schemas (which bring every package's).
#[allow(clippy::disallowed_methods)] // a test writes its own project
fn project() -> PathBuf {
    let dir = std::env::temp_dir().join(format!("flint_2204_names_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("caves")).unwrap();
    std::fs::create_dir_all(dir.join("music")).unwrap();
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schemas = schemas.to_string_lossy().replace('\\', "/");
    std::fs::write(
        dir.join("flint.toml"),
        format!("[project]\nschemas = [\"{schemas}\"]\n"),
    )
    .unwrap();
    std::fs::write(dir.join("caves/grotto.cave.toml"), RECIPE).unwrap();
    std::fs::write(dir.join("music/names.suite.toml"), SUITE).unwrap();
    write_wav(&dir.join("music/pad.wav"));
    let scene = dir.join("names.scene.toml");
    std::fs::write(&scene, SCENE).unwrap();
    scene
}

#[test]
fn every_subsystem_built_is_the_name_its_builder_registered() {
    let registry = crate::packages::registry();
    let named: BTreeSet<&str> = registry
        .subsystem_builders()
        .filter_map(|b| b.name)
        .collect();
    let unnamed: Vec<&str> = registry
        .subsystem_builders()
        .filter(|b| b.name.is_none())
        .map(|b| b.package)
        .collect();
    assert!(unnamed.is_empty(), "registered with no name: {unnamed:?}");

    let scene = project();
    let mut options = PlaytestOptions::new(scene.to_string_lossy());
    options.frame_step = 1.0 / 60.0;
    // The build: a name that differs panics in `build_for_scene` here
    let app = start(&options).expect("the scene starts");
    let built: BTreeSet<&str> = app.core.subsystems.names().into_iter().collect();
    let unwoken: Vec<&&str> = named.difference(&built).collect();
    assert!(
        unwoken.is_empty(),
        "the scene woke no subsystem named {unwoken:?} (built: {built:?}): give \
         SCENE what each needs"
    );
    let _ = std::fs::remove_dir_all(scene.parent().unwrap());
}
