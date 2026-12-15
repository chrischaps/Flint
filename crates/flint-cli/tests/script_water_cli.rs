//! A script's water and ambient (#2317), end to end through the real
//! binary: `set_water` and `set_ambient` called mid-play draw, from the
//! step that calls them, what a scene authoring the same `[environment]`
//! draws, byte for byte (`flint render --scripts`); and a playtest's
//! scripts read back the scene's water and what they set, with no renderer
//! at all. The renders skip themselves on a machine without a GPU.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A sunlit floor with two pillars and a warm lamp between them; no sky
/// entity, whose own ambient would lie over the scene's.
const ROOM: &str = r#"
[scene]
name = "Flooding Room"

[camera]
position = [0.0, 3.0, 7.0]
target = [0.0, 0.8, 0.0]
fov = 55.0

[entities.sun.light]
type = "directional"
direction = [0.4, 1.0, 0.3]
color = [1.0, 0.97, 0.9]
intensity = 3.0

[entities.lamp.transform]
position = [0.0, 1.2, 0.5]
[entities.lamp.light]
type = "point"
color = [1.0, 0.75, 0.5]
intensity = 20.0
range = 8.0

[entities.floor]
archetype = "floor"
[entities.floor.bounds]
min = [-6.0, -0.1, -6.0]
max = [6.0, 0.0, 6.0]
[entities.floor.material]
color = [0.85, 0.8, 0.7, 1.0]
roughness = 0.9

[entities.left]
archetype = "floor"
[entities.left.bounds]
min = [-2.2, 0.0, -0.4]
max = [-1.4, 2.5, 0.4]
[entities.left.material]
color = [0.7, 0.7, 0.75, 1.0]

[entities.right]
archetype = "floor"
[entities.right.bounds]
min = [1.4, 0.0, -0.4]
max = [2.2, 2.5, 0.4]
[entities.right.material]
color = [0.7, 0.7, 0.75, 1.0]
"#;

/// The water and ambient the flooded room has, as a scene writes them.
const FLOODED: &str = r#"
[environment]
ambient_sky = [0.02, 0.05, 0.07]
ambient_ground = [0.01, 0.02, 0.025]
water_absorption = [0.21, 0.055, 0.032]
water_surface = 6.0
caustics = 0.9
caustics_scale = 2.2
"#;

/// The room floods a quarter of a second in: the same water and ambient,
/// from a script.
const FLOOD: &str = r#"
fn on_update() {
    if total_time() >= 0.25 && type_of(get_water()) == "()" {
        set_water(#{
            water_absorption: [0.21, 0.055, 0.032],
            water_surface: 6.0,
            caustics: 0.9,
            caustics_scale: 2.2,
        });
        set_ambient([0.02, 0.05, 0.07], [0.01, 0.02, 0.025]);
    }
}
"#;

const DIRECTOR: &str = r#"
[entities.director.script]
source = "flood.rhai"
"#;

fn project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("script_water_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("dry.scene.toml"), format!("{ROOM}{DIRECTOR}")).unwrap();
    std::fs::write(dir.join("wet.scene.toml"), format!("{ROOM}{FLOODED}")).unwrap();
    std::fs::write(dir.join("scripts/flood.rhai"), FLOOD).unwrap();
    dir
}

fn schemas() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../schemas")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// `scene` at `time`, 96 x 72, with its scripts or without: `None` without
/// a GPU.
fn render(dir: &Path, scene: &str, time: &str, scripts: bool) -> Option<Vec<u8>> {
    let out = dir.join(format!(
        "{scene}-{time}{}.png",
        if scripts { "-scripts" } else { "" }
    ));
    let mut command = std::process::Command::new(FLINT);
    command
        .arg("render")
        .arg(dir.join(format!("{scene}.scene.toml")))
        .arg("--schemas")
        .arg(schemas())
        .arg("--schemas")
        .arg(schemas().join("examples"))
        .args([
            "--no-grid",
            "--time",
            time,
            "--width",
            "96",
            "--height",
            "72",
        ])
        .arg("-o")
        .arg(&out);
    if scripts {
        command.args(["--scripts", "--strict-scripts"]);
    }
    let o = command.output().expect("run flint");
    if !o.status.success() && stderr(&o).contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return None;
    }
    assert!(o.status.success(), "flint failed: {}", stderr(&o));
    Some(image::open(&out).unwrap().to_rgba8().into_raw())
}

/// The mean of red over blue a pixel: water takes red first.
fn red_over_blue(pixels: &[u8]) -> f64 {
    let n = pixels.len() / 4;
    let sum: i64 = pixels
        .chunks_exact(4)
        .map(|p| i64::from(p[0]) - i64::from(p[2]))
        .sum();
    sum as f64 / n as f64
}

#[test]
fn water_and_ambient_a_script_sets_mid_play_draw_as_the_scenes_own() {
    let dir = project("mid_play");
    let Some(before) = render(&dir, "dry", "0.1", true) else {
        return;
    };
    // Before the call the room is dry, the frame the scene's without
    // scripts
    let dry = render(&dir, "dry", "0.1", false).unwrap();
    assert!(
        before == dry,
        "before set_water the frame is the dry room's"
    );

    // From the step that calls them on, the room is the flooded scene's,
    // its caustics at the same clock
    let after = render(&dir, "dry", "0.5", true).unwrap();
    let flooded = render(&dir, "wet", "0.5", false).unwrap();
    let differing = after
        .chunks_exact(4)
        .zip(flooded.chunks_exact(4))
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(
        differing, 0,
        "a script's water and ambient draw as the scene's [environment]"
    );
    // ...and that is not the dry room: the water took the red
    let (dry_tint, wet_tint) = (red_over_blue(&dry), red_over_blue(&after));
    assert!(
        wet_tint + 10.0 < dry_tint,
        "red over blue, dry {dry_tint:.1}, flooded {wet_tint:.1}"
    );
}

/// The checks a playtest runs with no renderer: the scene's water and
/// ambient read back with every key filled in, then each call's.
const READS: &str = r##"
fn on_init() {
    let w = get_water();
    test_assert(w.water_surface == 6.0, "the scene's surface");
    test_assert(w.caustics == 0.9, "the scene's caustics");
    test_assert(w.caustics_depth == 12.0, "a key the scene leaves out is its default");
    test_assert(get_ambient().ground[2] == 0.025, "the scene's ambient");

    w.water_surface = ();
    w.caustics = 0.0;
    set_water(w);
    let back = get_water();
    test_assert(!("water_surface" in back), "a surface taken away");
    test_assert(back.water_absorption[0] == 0.21, "the rest kept");

    clear_water();
    test_assert(type_of(get_water()) == "()", "cleared: no water");

    set_ambient([0.5, 0.5, 0.5], "#000000");
    test_assert(get_ambient().sky[1] == 0.5 && get_ambient().ground[1] == 0.0, "the ambient set");
    test_pass();
}
"##;

#[test]
fn a_playtests_scripts_read_back_the_scenes_water_and_what_they_set() {
    let dir = project("reads");
    std::fs::write(dir.join("reads.rhai"), READS).unwrap();
    let schemas = schemas();
    let examples = schemas.join("examples");
    let out = std::process::Command::new(FLINT)
        .current_dir(&dir)
        .arg("--json")
        .arg("playtest")
        .arg("wet.scene.toml")
        .arg("--schemas")
        .arg(&schemas)
        .arg("--schemas")
        .arg(&examples)
        .args(["--test-script", "reads.rhai", "--timeout", "2"])
        .output()
        .expect("run flint");
    let d: Value = serde_json::from_slice(&out.stdout).unwrap_or_else(|e| {
        panic!(
            "{e}: {}\n{}",
            String::from_utf8_lossy(&out.stdout),
            stderr(&out)
        )
    });
    assert!(out.status.success(), "{d:#}");
    assert_eq!(d["ended"], "test_pass", "{d:#}");
    assert_eq!(d["assertions"][0]["failed"], 0, "{d:#}");
    assert_eq!(d["script_errors"].as_array().unwrap().len(), 0, "{d:#}");
}
