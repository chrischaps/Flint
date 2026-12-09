//! A range's tiles streamed by distance in the hosts that must be the same
//! every run (#1889): a playtest's camera flies across three tiles and
//! reads the same bytes twice, and a still binds only the tiles its camera
//! needs.
//!
//! The scene is `tests/fixtures/scenes/terrain/stream_flight.scene.toml`:
//! nine 256 m tiles of `stream.terrain.toml`, each in within 100 m of the
//! camera and out past 125 m, and a camera flown along the middle row at
//! 40 m/s by `scripts/stream_flight.rhai`, which logs each second the
//! ground under it, how far down a ray meets a collider, and how many
//! trunks stand.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

const SCENE: &str = "tests/fixtures/scenes/terrain/stream_flight.scene.toml";

fn playtest() -> Vec<u8> {
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["--json", "playtest", SCENE, "--timeout", "20"])
        .output()
        .expect("run flint");
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    out.stdout
}

/// Measured (2026-11-29): the camera starts over the west tile with its
/// 135 trunks; the middle tile comes in at x 156 (100 m short of it: 261
/// trunks), the west one goes at x 381 (125 m past it: 126), the east one
/// comes in at x 412 (264) and the middle one goes at x 637 (138). Every
/// second after the first step a ray from the camera meets the ground 30 m
/// down: the heightfield is the tile's, in with it.
#[test]
fn a_playtest_crossing_three_tiles_streams_them_and_reads_the_same_bytes_twice() {
    let first = playtest();
    let second = playtest();
    assert!(first == second, "two runs differ");

    let report: Value = serde_json::from_slice(&first).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = report["log"].as_object().expect("the flight's log");
    let marks: Vec<[f64; 4]> = (0..=17)
        .map(|k| {
            let a = log[&format!("at_{k}")].as_array().unwrap();
            std::array::from_fn(|i| a[i].as_f64().unwrap())
        })
        .collect();
    // Under the camera there is always ground to meet (the first mark is
    // before physics' first step, which no ray sees past)
    for (k, [x, _, down, _]) in marks.iter().enumerate().skip(1) {
        assert!(
            *down > 0.0 && *down <= 30.01,
            "at {k} s (x {x}): no collider under the camera ({down})"
        );
    }
    // The forest comes and goes with its tiles: more trunks once the
    // middle tile is in, fewer once the west one is out, and the east
    // one's at the end
    let trunks: Vec<f64> = marks.iter().map(|m| m[3]).collect();
    let rose = trunks.windows(2).filter(|w| w[1] > w[0]).count();
    let fell = trunks.windows(2).filter(|w| w[1] < w[0]).count();
    assert!(rose >= 2 && fell >= 2, "{trunks:?}");
    assert_ne!(trunks[0], trunks[17], "{trunks:?}");
    let most = trunks.iter().copied().fold(0.0, f64::max);
    assert!(
        most < 2.5 * trunks[0],
        "more than two tiles' trunks at once: {trunks:?}"
    );
}

/// A still binds the tiles within their load radius of its camera and no
/// others: Stream Flight's camera stands over the west tile of the middle
/// row, 216 m from the next.
#[test]
fn a_still_binds_only_the_tiles_its_camera_needs() {
    let out_png = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_still.png");
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args([
            "render",
            SCENE,
            "--output",
            out_png.to_str().unwrap(),
            "--width",
            "160",
            "--height",
            "90",
            "--no-grid",
        ])
        .output()
        .expect("run flint");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("[terrain] Loaded terrain: 33x33 heightmap, 4 chunks"),
        "one tile, not nine: {text}"
    );
}

/// #1893: the tiles a still leaves out still stand, as their stand-ins.
/// Straight down over the middle tile from 1,200 m, the bind builds that
/// tile alone (its neighbours are 128 m off, past their 100 m), and the
/// four corner tiles, 2 x 256 m off the middle's centre each way, draw
/// where until #1893 the clear colour showed.
#[test]
fn a_still_draws_the_tiles_it_left_out_as_their_stand_ins() {
    let out_png = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_stand_ins.png");
    let out = Command::new(FLINT)
        .current_dir(repo())
        .env("RUST_LOG", "flint_terrain=info")
        .args([
            "render",
            SCENE,
            "--output",
            out_png.to_str().unwrap(),
            "--width",
            "160",
            "--height",
            "160",
            "--target",
            "384,0,384",
            "--distance",
            "1200",
            "--pitch",
            "89.9",
            "--yaw",
            "0",
            "--no-grid",
        ])
        .output()
        .expect("run flint");
    let text = format!(
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    assert!(out.status.success(), "{text}");
    assert!(
        text.contains("8 terrain tiles left to stream in drawn as stand-ins"),
        "{text}"
    );
    let image = image::open(&out_png).unwrap().to_rgb8();
    // Past the range's edge: the clear colour
    let outside = *image.get_pixel(2, 2);
    // The corner tiles' middles: 256 m of 693 m (1,200 m x tan 30) from the
    // frame's middle, 80 px, so 30 px each way
    for (x, y) in [(50, 50), (110, 50), (50, 110), (110, 110)] {
        assert_ne!(
            *image.get_pixel(x, y),
            outside,
            "nothing drawn at ({x}, {y}), a corner tile left out"
        );
    }
}
