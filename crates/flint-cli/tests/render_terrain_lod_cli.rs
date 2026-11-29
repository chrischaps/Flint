//! The terrain's distance LOD (#1822), read from a frame's description:
//! each chunk draws one level, picked from the camera, in the scene pass
//! and in every shadow cascade alike; no LOD is a chunk a draw, whole; and
//! the quality key `lod_scale` moves the switches. The scene is the
//! terrain package's golden `terrain-lod-seams` (`lod.scene.toml`: 16 x 16
//! chunks of 16 quads, `lod_distance = 90`). Skips without a GPU.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");
const CHUNKS: usize = 16 * 16;
/// A full chunk's grid: 16 x 16 quads, two triangles each (skirts on top).
const FULL: u64 = 16 * 16 * 2;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn out_dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_terrain_lod_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// The frame's description, or `None` without a GPU.
fn described(name: &str, extra: &[&str]) -> Option<Value> {
    let dir = out_dir(name);
    let dump = dir.join("frame.json");
    let run = std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("render")
        .arg("packages/terrain/goldens/scenes/lod.scene.toml")
        .args(["--schemas", "schemas", "--schemas", "schemas/examples"])
        .args([
            "--width",
            "160",
            "--height",
            "90",
            "--no-grid",
            "--pitch",
            "5",
        ])
        .args(extra)
        .arg("-o")
        .arg(dir.join("frame.png"))
        .arg("--frame-dump")
        .arg(&dump)
        .output()
        .expect("run flint");
    if !run.status.success() && stderr(&run).contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return None;
    }
    assert!(run.status.success(), "{name}: {}", stderr(&run));
    Some(serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap())
}

fn pass<'a>(passes: &'a Value, name: &str) -> &'a Value {
    passes
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == name)
        .unwrap_or_else(|| panic!("no pass {name}"))
}

fn list(p: &Value, key: &str) -> Vec<Value> {
    p[key].as_array().cloned().unwrap_or_default()
}

/// The terrain draws a pass lists, drawn and culled, with each one's
/// triangles and why it was culled.
fn terrain(p: &Value) -> (Vec<u64>, Vec<String>) {
    let ours = |d: &&Value| d["kind"] == "Terrain";
    let drawn = list(p, "draws")
        .iter()
        .filter(ours)
        .map(|d| d["triangles"].as_u64().unwrap())
        .collect();
    let culled = list(p, "culled")
        .iter()
        .filter(ours)
        .map(|d| d["culled"].as_str().unwrap_or("").to_string())
        .collect();
    (drawn, culled)
}

/// One level of each chunk is weighed in every pass, the camera's: the
/// scene pass sets the other two aside for LOD, and each shadow cascade
/// sees one item a chunk (drawn, or outside its layer), never another
/// level, so a shadow is cast by the level the camera sees, not by the one
/// the light's distance would pick.
#[test]
fn each_shadow_cascade_draws_the_level_the_camera_picked() {
    let Some(frame) = described("lod", &[]) else {
        return;
    };
    let scene = pass(&frame["passes"], "Scene");
    let (drawn, culled) = terrain(scene);
    let lod = culled.iter().filter(|c| *c == "lod").count();
    assert_eq!(lod, 2 * CHUNKS, "two of three levels set aside a chunk");
    assert_eq!(drawn.len() + culled.len() - lod, CHUNKS);
    assert!(
        drawn.iter().any(|t| *t >= FULL),
        "a full level near: {drawn:?}"
    );
    assert!(
        drawn.iter().any(|t| *t < FULL / 4 + 100),
        "a quarter level far: {drawn:?}"
    );
    assert_eq!(
        frame["stats"]["lod_culled_draws"].as_u64(),
        Some(2 * CHUNKS as u64)
    );

    let cascades = list(pass(&frame["passes"], "Shadows"), "passes");
    assert!(!cascades.is_empty(), "the sun casts");
    for cascade in &cascades {
        let (drawn, culled) = terrain(cascade);
        assert_eq!(drawn.len() + culled.len(), CHUNKS, "{}", cascade["name"]);
        assert!(culled.iter().all(|c| c != "lod"));
    }
}

/// Without `lod_distance` a chunk is one draw of its own triangles at any
/// distance, as before #1822.
#[test]
fn no_lod_distance_draws_every_chunk_whole() {
    let Some(frame) = described("off", &["--set", "hills.terrain.lod_distance=0"]) else {
        return;
    };
    let (drawn, culled) = terrain(pass(&frame["passes"], "Scene"));
    assert_eq!(drawn.len() + culled.len(), CHUNKS);
    assert!(culled.iter().all(|c| c == "frustum"), "{culled:?}");
    assert!(drawn.iter().all(|t| *t == FULL), "{drawn:?}");
}

/// The quality key `lod_scale` multiplies the switches: at 1000 every
/// chunk in view is near enough for its full level.
#[test]
fn lod_scale_moves_the_switches() {
    let Some(frame) = described("scale", &["--quality", "lod_scale=1000"]) else {
        return;
    };
    let (drawn, _) = terrain(pass(&frame["passes"], "Scene"));
    assert!(!drawn.is_empty());
    assert!(drawn.iter().all(|t| *t >= FULL), "{drawn:?}");
}

/// The scene pass's terrain triangles in the last frame of a second of
/// `lod_walk.scene.toml` (#1861), its camera walked from `from` onto the
/// seams golden's pose and left there; `None` without a GPU.
fn walked_to_the_pose(name: &str, from: &str) -> Option<u64> {
    let dir = out_dir(name);
    let dump = dir.join("frame.json");
    let run = std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("render")
        .arg("tests/fixtures/scenes/terrain/lod_walk.scene.toml")
        .args(["--schemas", "schemas", "--schemas", "schemas/examples"])
        .args(["--width", "160", "--height", "90", "--no-grid"])
        .args(["--scripts", "--time", "0..1", "--fps", "30"])
        .args(["--set", &format!("walker.transform.position={from}")])
        .arg("-o")
        .arg(dir.join("f-%05d.png"))
        .arg("--frame-dump")
        .arg(&dump)
        .output()
        .expect("run flint");
    if !run.status.success() && stderr(&run).contains("headless render context") {
        eprintln!("no GPU adapter: skipped");
        return None;
    }
    assert!(run.status.success(), "{name}: {}", stderr(&run));
    let frame: Value = serde_json::from_str(&std::fs::read_to_string(dump).unwrap()).unwrap();
    let (drawn, _) = terrain(pass(&frame["passes"], "Scene"));
    Some(drawn.iter().sum())
}

/// The switch margin (#1861): a chunk keeps the level it was drawn at until
/// the camera is clear of the switch, so the same pose draws coarser walked
/// onto from 15 m back than stood on all along, and finer walked onto from
/// 15 m in. With no memory (#1822) the three drew the same triangles.
#[test]
fn a_chunk_keeps_its_level_until_the_camera_is_clear_of_the_switch() {
    let (Some(still), Some(walked_in), Some(walked_out)) = (
        walked_to_the_pose("still", "0,70,100"),
        walked_to_the_pose("in", "0,70,115"),
        walked_to_the_pose("out", "0,70,85"),
    ) else {
        return;
    };
    assert!(
        walked_in < still && still < walked_out,
        "in {walked_in}, still {still}, out {walked_out}"
    );
}
