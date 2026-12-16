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
use std::collections::BTreeMap;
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

/// #1975: a ball left resting on a tile the camera flies away from is
/// where it was when the camera comes back. Stream Return
/// (`tests/fixtures/scenes/terrain/stream_return.scene.toml`): a 3 m ball
/// dropped on the west tile of the middle row rolls into a hollow and
/// rests; the camera flies to x = 720, where its tile is out, waits 10 s
/// and comes back. Measured (2026-12-09): it rests at (112.52, 43.87,
/// 351.99) at 43.1 s, 40.7 m under the ray beside it; halfway through the
/// wait no collider is there at all, and it is where it rested to the bit,
/// and again once its tile is back. Without the hold it fell through
/// (#1975: the Range's ball went from y 262 to -9,431 in 75 s).
#[test]
fn a_ball_left_resting_on_a_tile_that_streams_out_is_where_it_was_when_the_camera_comes_back() {
    let run = |_: u8| {
        let out = Command::new(FLINT)
            .current_dir(repo())
            .args([
                "--json",
                "playtest",
                "tests/fixtures/scenes/terrain/stream_return.scene.toml",
                "--timeout",
                "120",
            ])
            .output()
            .expect("run flint");
        assert!(
            out.status.success(),
            "{}\n{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
        out.stdout
    };
    let first = run(1);
    assert!(first == run(2), "two runs differ");

    let report: Value = serde_json::from_slice(&first).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    let rest = &log["rest"];
    assert!(rest.is_array(), "{report:#}");
    assert!(
        log["ground_at_rest"].as_f64().unwrap() > 0.0,
        "ground under it at rest: {report:#}"
    );
    // The camera away, its tile is out: nothing to stand on, and still
    // the ball is where it lay
    assert_eq!(
        log["ground_while_away"].as_f64(),
        Some(-1.0),
        "its tile still in while the camera was away: {report:#}"
    );
    assert_eq!(&log["ball_while_away"], rest, "it moved while held");
    // Back, its ground is in again, and the ball where it was, to the bit
    assert_eq!(&log["back"], rest, "not where it was");
    assert_eq!(log["ground_back"], log["ground_at_rest"], "{report:#}");
}

/// `flint playtest` of `scene` (from the repo), its JSON report.
fn playtest_report(scene: &Path) -> Vec<u8> {
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["--json", "playtest"])
        .arg(scene)
        .args(["--timeout", "60"])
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

/// #1990: a script holds a streamed range's ground in round two points
/// neither within the camera's load radius, and puts a crate on each.
/// Hold (`tests/fixtures/scenes/terrain/hold.scene.toml`): 512 m tiles in
/// within 100 m of a camera parked on the west tile. The far point is on
/// the east tile, 1,100 m off; the checkpoint on the middle tile.
/// Measured (2026-12-10): before the holds neither point's ground is in
/// and a ray there meets nothing; both are said ready at 0.033 s (the
/// frame after the frame after the hold: a playtest makes a tile in the
/// frame it is wanted); the crate moved to the far point rests 1.005 m
/// over the ground (a 2 m crate); the checkpoint, held all along, is in
/// and has its collider in the frame the crate is put there, which rests
/// 1.010 m over it. Let go, the far tile is out again a second later.
/// Without the hold (the control), the crate put on the far point never
/// meets ground: physics holds it where it was put (#1975).
#[test]
fn a_held_point_a_kilometre_from_the_camera_has_ground_a_body_stands_on() {
    let scene = Path::new("tests/fixtures/scenes/terrain/hold.scene.toml");
    let first = playtest_report(scene);
    assert!(first == playtest_report(scene), "two runs differ");
    let report: Value = serde_json::from_slice(&first).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    let num = |key: &str| {
        log[key]
            .as_f64()
            .unwrap_or_else(|| panic!("{key}: {report:#}"))
    };

    // Before any hold: no ground at either point
    assert_eq!(log["far_ready_before"], false, "{report:#}");
    assert_eq!(log["cp_ready_before"], false, "{report:#}");
    assert_eq!(num("far_ground_before"), -1.0, "{report:#}");

    // Held, each said ready once, in the first frames
    let handles = log["handles"].as_array().expect("two handles");
    for handle in handles {
        let at = num(&format!("ready_{handle}"));
        assert!(at < 0.1, "hold {handle} ready at {at} s");
    }
    // The far point's collider was there when the event came, 60 m down
    // from 60 m over its ground
    assert!((num("far_ground") - 60.0).abs() < 0.01, "{report:#}");
    // The crate put there stands on it, a kilometre from the camera
    let far_rest = log["far_rest"].as_array().expect("the crate rested far");
    let dx = far_rest[0].as_f64().unwrap() - 200.0;
    assert!(dx > 1000.0, "{dx} m from the camera");
    assert!(
        (num("far_rest_over_ground") - 1.0).abs() < 0.05,
        "{report:#}"
    );

    // The checkpoint, held all along: in the frame it was asked, with its
    // collider, and the crate put there stands on it
    assert_eq!(log["cp_ready"], true, "{report:#}");
    assert!((num("cp_ground") - 60.0).abs() < 0.01, "{report:#}");
    assert!(
        (num("cp_rest_over_ground") - 1.0).abs() < 0.05,
        "{report:#}"
    );

    // Released (the second release of one handle finds none), and the
    // far tile goes
    assert_eq!(
        log["released"],
        serde_json::json!([true, true, false]),
        "{report:#}"
    );
    assert_eq!(log["far_ready_after"], false, "{report:#}");
    assert_eq!(num("far_ground_after"), -1.0, "{report:#}");

    // The control: Hold with no hold, the crate put on the far point
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("terrain_hold_control");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let fixtures = repo().join("tests/fixtures/scenes/terrain");
    for file in ["hold.scene.toml", "hold.terrain.toml"] {
        std::fs::copy(fixtures.join(file), dir.join(file)).unwrap();
    }
    std::fs::write(
        dir.join("scripts/hold.rhai"),
        "let put_at = -1.0;\n\
         fn on_update() {\n\
         \x20   let crate = get_entity(\"crate\");\n\
         \x20   let t = total_time();\n\
         \x20   if put_at < 0.0 {\n\
         \x20       test_log(\"ready\", terrain_ready_at(1300.0, 768.0));\n\
         \x20       set_position(crate, 1300.0, terrain_height(1300.0, 768.0) + 3.0, 768.0);\n\
         \x20       set_velocity(crate, 0.0, 0.0, 0.0);\n\
         \x20       put_at = t;\n\
         \x20   } else if t - put_at >= 3.0 {\n\
         \x20       let p = get_position(crate);\n\
         \x20       test_log(\"over_ground\", p.y - terrain_height(p.x, p.z));\n\
         \x20       test_log(\"still_ready\", terrain_ready_at(1300.0, 768.0));\n\
         \x20       test_pass();\n\
         \x20   }\n\
         }\n",
    )
    .unwrap();
    let control: Value = serde_json::from_slice(&playtest_report(&dir.join("hold.scene.toml")))
        .expect("one JSON document");
    assert_eq!(control["passed"], true, "{control:#}");
    let log = &control["log"];
    assert_eq!(log["ready"], false, "{control:#}");
    assert_eq!(log["still_ready"], false, "{control:#}");
    let over = log["over_ground"].as_f64().expect("where it was");
    assert!(
        over > 2.5,
        "no hold, yet the crate came down onto ground: {control:#}"
    );
}

/// #2269: Hold again at 240 frames a second, where frames come between
/// physics' 60 steps a second as in a free-running `flint play`. The far
/// tile is said ready at 0.0083 s, before the first step, and the ray in
/// that frame meets its ground: physics brings Rapier's query pipeline up
/// to a collider made between steps (the tile's heightfield, put in at
/// the frame before's `Stage::Scripts`). Measured (2026-12-15): 60.000 m
/// down at 240 and 144 fps; before #2269 the ray met nothing (-1) at both,
/// and at 60 fps, where a step always falls between, 60 m alike.
#[test]
fn a_held_points_ground_meets_a_ray_in_the_frame_it_is_ready_between_steps() {
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args([
            "--json",
            "playtest",
            "tests/fixtures/scenes/terrain/hold.scene.toml",
        ])
        .args([
            "--frame-step",
            &(1.0f64 / 240.0).to_string(),
            "--timeout",
            "60",
        ])
        .output()
        .expect("run flint");
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    let far = log["handles"][1].clone();
    let ready = log[format!("ready_{far}")]
        .as_f64()
        .expect("the far hold ready");
    assert!(
        ready < 1.0 / 60.0,
        "ready at {ready} s, after a step: {report:#}"
    );
    let ground = log["far_ground"].as_f64().expect("the far ray");
    assert!(
        (ground - 60.0).abs() < 0.01,
        "the ray in the ready frame met {ground}: {report:#}"
    );
}

/// #2268: a held point's trees are entities a kilometre from the camera.
/// Hold Forest (`tests/fixtures/scenes/terrain/hold_forest.scene.toml`):
/// Hold's range with a stand of pines round the far point, which hand over
/// to cards at 250 m, so with the camera 1,100 m off a pine there is an
/// entity only if a hold wants it. The script holds the far point and the
/// checkpoint (where nothing grows), 20 m round each, and throws a
/// weightless ball at the trunk nearest the far point.
/// Measured (2026-12-15): no trunk before the holds; once the far point is
/// ready (0.033 s) its stand's 99 trunks stand, 8 within the radius, the
/// farthest 83 m off (the stand's whole), none within 454 m of the
/// checkpoint; the ball stops 0.599 m short of the trunk's axis (its 0.2 m
/// and the trunk's 0.4). On main the same run has the ground and no
/// trunk. With no hold the ground isn't in, so there is no control to run.
#[test]
fn a_ball_thrown_at_a_tree_round_a_held_point_far_from_the_camera_stops_at_its_trunk() {
    let scene = Path::new("tests/fixtures/scenes/terrain/hold_forest.scene.toml");
    let first = playtest_report(scene);
    assert!(first == playtest_report(scene), "two runs differ");
    let report: Value = serde_json::from_slice(&first).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    let num = |key: &str| {
        log[key]
            .as_f64()
            .unwrap_or_else(|| panic!("{key}: {report:#}"))
    };

    // The camera's tile has no forest, and the stand is a kilometre off
    assert_eq!(num("trunks_before"), 0.0, "{report:#}");
    // Held: the trunks round the far point stand
    assert!(num("trunks_round_far") > 0.0, "{report:#}");
    // ...and none past the patches a hold wants: a tree within the radius
    // and 64 m more (`PATCH_LEAD`), and a 64 m patch's diagonal past that
    let farthest = 20.0 + 64.0 + 64.0 * std::f64::consts::SQRT_2;
    assert!(num("farthest_from_far") <= farthest, "{report:#}");
    // The checkpoint's hold has no forest round it, and spawns none
    assert!(num("nearest_checkpoint") > 200.0, "{report:#}");

    // The ball stops at the trunk: short of its axis by the two radii
    let tree = log["tree"].as_array().expect("a tree to throw at");
    let ball = log["ball"].as_array().expect("where the ball is");
    let tree_x = tree[0].as_f64().unwrap();
    assert!(tree_x - 200.0 > 1000.0, "the tree is {tree_x}");
    let stopped = ball[0].as_f64().unwrap();
    let reach = 0.4 + 0.2;
    assert!(
        stopped < tree_x - reach + 0.05,
        "the ball passed the trunk: {report:#}"
    );
    assert!(
        stopped > tree_x - reach - 0.3,
        "the ball stopped before the trunk: {report:#}"
    );
}

/// #2287: a point on a streamed tile that is out reads its stand-in's
/// ground, not the nearest tile in's edge. Stand-in Ground
/// (`tests/fixtures/scenes/terrain/stand_in_ground.scene.toml`): a 2 x 2
/// range of 512 m tiles on a 400 m slope, the camera on the south-west
/// tile. The script puts a crate 1 m over `terrain_height` at (800, 900)
/// on the north-east tile with no hold, as SkiMountain's restart put its
/// skier, then holds the point in.
/// Measured (2026-12-12): out, the point reads 395.37 m; in, 395.68 (the
/// stand-in steps 32 m); the in tile's corner, which it read before, is
/// 201.73. The crate waits where it was put, lands once the tile is in and
/// rests 1.04 m over the snow, 0.21 m above where it was put. Headless
/// (the ground reader) and rendered (the scene binder) read alike.
#[test]
fn a_point_on_a_tile_that_is_out_reads_its_stand_in_not_another_tiles_edge() {
    let scene = Path::new("tests/fixtures/scenes/terrain/stand_in_ground.scene.toml");
    let headless = playtest_report(scene);
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["--json", "playtest"])
        .arg(scene)
        .args(["--render", "--timeout", "60"])
        .output()
        .expect("run flint");
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&headless).expect("one JSON document");
    let rendered: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    assert_eq!(*log, rendered["log"], "the binder and the reader differ");
    let num = |key: &str| {
        log[key]
            .as_f64()
            .unwrap_or_else(|| panic!("{key}: {report:#}"))
    };

    // Out at first, in once held
    assert_eq!(log["ready_before"], false, "{report:#}");
    assert_eq!(log["ready_after"], true, "{report:#}");
    // Out, within a stand-in's error of the tile's ground; what it read
    // before was the in tile's corner, 190 m down the slope
    let (read_out, read_in) = (num("read_out"), num("read_in"));
    assert!((read_out - read_in).abs() < 1.0, "{report:#}");
    assert!((num("corner") - read_in).abs() > 100.0, "{report:#}");
    // Put there, the crate waited (no ground), then landed and rests on it
    assert_eq!(num("waited"), num("put"), "{report:#}");
    assert!((num("rest") - num("put")).abs() < 1.0, "{report:#}");
    assert!((num("over_ground") - 1.0).abs() < 0.1, "{report:#}");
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

/// Stream Flight played in `flint play` (a playtest watches no file) with
/// `scripts/stream_save.rhai`, from a copy of its recipe in `dir`, in a
/// small window that never takes the keyboard, at 0.1 s a frame. `save`:
/// the recipe written over with the taller one when the script asks (its
/// log line on stderr), which the run reads while it holds; otherwise the
/// taller one is there from the start. The script's marks by name, and
/// stderr; `None` without a GPU.
fn play_with_a_save(dir: &Path, save: bool) -> Option<(BTreeMap<String, Vec<f64>>, String)> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let fixtures = repo().join("tests/fixtures/scenes/terrain");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let scene = std::fs::read_to_string(fixtures.join("stream_flight.scene.toml"))
        .unwrap()
        .replace("stream_flight.rhai", "stream_save.rhai");
    std::fs::write(dir.join("stream_save.scene.toml"), scene).unwrap();
    let script = std::fs::read_to_string(fixtures.join("scripts/stream_save.rhai")).unwrap();
    let script = if save {
        script
    } else {
        script.replace("let waits = true;", "let waits = false;")
    };
    std::fs::write(dir.join("scripts/stream_save.rhai"), script).unwrap();
    let recipe = std::fs::read_to_string(fixtures.join("stream.terrain.toml")).unwrap();
    let taller = recipe.replace("height_scale = 120.0", "height_scale = 180.0");
    assert_ne!(recipe, taller);
    let recipe_path = dir.join("stream.terrain.toml");
    std::fs::write(&recipe_path, if save { &recipe } else { &taller }).unwrap();

    let listed = Command::new(FLINT)
        .args(["render", "--list-gpus", "--json"])
        .output()
        .expect("run flint");
    let gpus: Value = serde_json::from_slice(&listed.stdout).unwrap_or(Value::Null);
    if !gpus["adapters"].as_array().is_some_and(|a| !a.is_empty()) {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter to play Stream Flight on");
        return None;
    }
    let mut child = Command::new(FLINT)
        .current_dir(repo())
        .env(
            "RUST_LOG",
            "warn,script=info,player=info,flint_terrain=info",
        )
        .arg("play")
        .arg(dir.join("stream_save.scene.toml"))
        .args(["--no-activate", "--width", "320", "--height", "180"])
        .args(["--frame-step", "0.1", "--exit-after", "600"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run flint");
    let mut log = String::new();
    let mut marks = BTreeMap::new();
    for line in BufReader::new(child.stderr.take().unwrap()).lines() {
        let line = line.unwrap();
        if line.contains("save the recipe now") {
            std::fs::write(&recipe_path, &taller).unwrap();
        } else if let Some(at) = line.find("[stream_save] ") {
            let (name, values) = line[at + 14..].split_once(' ').unwrap();
            let values: Vec<f64> = values
                .trim_matches(|c| c == '[' || c == ']')
                .split(',')
                .map(|v| v.trim().parse().unwrap())
                .collect();
            marks.insert(name.to_string(), values);
        }
        log.push_str(&line);
        log.push('\n');
    }
    let status = child.wait().unwrap();
    assert!(status.success(), "{log}");
    assert!(
        marks.contains_key("west"),
        "the flight never came back: {log}"
    );
    Some((marks, log))
}

/// #1950: saving a streamed range's recipe while it plays rebuilds the
/// tiles in at the time and no others. The camera starts over the west
/// tile and flies to the east one, where only that tile is in; the recipe
/// is saved there, taller. The east tile is built again (its ground, its
/// heightfield and its trunks), the west tile it started on isn't, and
/// flying back the west tile streams in from the saved recipe. Every mark
/// after the save is the run's that had the taller recipe from the start:
/// the ground, a ray down to the collider and the trunk count, which the
/// rebuilt tile's new trees leave as they should when it goes.
#[test]
fn saving_a_streamed_ranges_recipe_rebuilds_the_tiles_in_and_no_others() {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_save");
    let _ = std::fs::remove_dir_all(&tmp);
    let Some((saved, log)) = play_with_a_save(&tmp.join("saved"), true) else {
        return;
    };
    let Some((fresh, _)) = play_with_a_save(&tmp.join("fresh"), false) else {
        return;
    };
    let rebuilt: Vec<&str> = log
        .lines()
        .filter(|l| l.contains("' rebuilt from"))
        .collect();
    assert_eq!(rebuilt.len(), 1, "{log}");
    assert!(rebuilt[0].contains("'stream_2_1'"), "{log}");
    assert!(
        log.contains("1 of its 9 tiles are in and built again"),
        "{log}"
    );
    // Over the east tile before the save: the recipe as it was
    assert_ne!(
        saved["east"][0], fresh["east"][0],
        "the save made no taller range"
    );
    // After it: what the taller recipe makes from the start, a collider
    // 30 m under the camera
    assert_eq!(saved["rebuilt"], fresh["rebuilt"], "{log}");
    assert!((saved["rebuilt"][1] - 30.0).abs() < 0.01, "{log}");
    // And the west tile, out at the save, streams in from it
    assert_eq!(saved["west"], fresh["west"], "{log}");
}

/// Stream Flight in a copy of the range in `dir` whose pines hand over to
/// impostors 25 m off when `cards` (`impostor = { distance = 20, fade = 5
/// }`), else meshes at every distance, flown by `stream_patches.rhai`: the
/// playtest's report, and each second's `[x, trunks, trunks within 25 m,
/// the farthest trunk's distance]`.
fn patches_playtest(dir: &Path, cards: bool) -> (Vec<u8>, Vec<[f64; 4]>) {
    let fixtures = repo().join("tests/fixtures/scenes/terrain");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let scene = std::fs::read_to_string(fixtures.join("stream_flight.scene.toml"))
        .unwrap()
        .replace("stream_flight.rhai", "stream_patches.rhai");
    std::fs::write(dir.join("stream_patches.scene.toml"), scene).unwrap();
    std::fs::copy(
        fixtures.join("scripts/stream_patches.rhai"),
        dir.join("scripts/stream_patches.rhai"),
    )
    .unwrap();
    let recipe = std::fs::read_to_string(fixtures.join("stream.terrain.toml")).unwrap();
    let collider = "collider = { radius = 0.4, height = 6.0 }";
    assert!(recipe.contains(collider));
    let recipe = if cards {
        recipe.replace(
            collider,
            &format!("{collider}\nimpostor = {{ distance = 20.0, fade = 5.0 }}"),
        )
    } else {
        recipe
    };
    std::fs::write(dir.join("stream.terrain.toml"), recipe).unwrap();
    let out = Command::new(FLINT)
        .current_dir(repo())
        .arg("--json")
        .arg("playtest")
        .arg(dir.join("stream_patches.scene.toml"))
        .args(["--timeout", "20"])
        .output()
        .expect("run flint");
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = report["log"].as_object().expect("the flight's log");
    let marks = (0..=17)
        .map(|k| {
            let a = log[&format!("at_{k}")].as_array().unwrap();
            std::array::from_fn(|i| a[i].as_f64().unwrap())
        })
        .collect();
    (out.stdout, marks)
}

/// #1974: a streamed tile's trees are entities by patch near the camera.
/// With the pines' meshes drawn only within 25 m, the trunks standing are
/// those of the 64 m patches within reach of the camera (25 m, and the
/// 64 m lead, kept 32 m more), not every tree of every tile in. Every
/// trunk within 25 m is still there (the same count as the range whose
/// pines are meshes everywhere, mark by mark), none stands farther than a
/// patch past where it goes, and two runs read the same bytes.
#[test]
fn a_streamed_tiles_trees_are_entities_by_patch_near_the_camera() {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_patches");
    let _ = std::fs::remove_dir_all(&tmp);
    let (first, patched) = patches_playtest(&tmp.join("cards"), true);
    let (second, _) = patches_playtest(&tmp.join("cards"), true);
    assert!(first == second, "two runs differ");
    let (_, whole) = patches_playtest(&tmp.join("meshes"), false);
    // Reach 25, lead 64, keep 32, and a 64 m patch's diagonal
    let farthest = 25.0 + 64.0 + 32.0 + 64.0 * std::f64::consts::SQRT_2;
    for (k, (p, w)) in patched.iter().zip(&whole).enumerate() {
        assert_eq!(p[0], w[0], "at {k} s");
        assert_eq!(p[2], w[2], "at {k} s: a trunk within reach is missing");
        assert!(p[3] <= farthest, "at {k} s: a trunk {} m off", p[3]);
        assert!(
            p[1] <= w[1],
            "at {k} s: {} trunks, past the tiles' {}",
            p[1],
            w[1]
        );
    }
    assert!(
        patched.iter().any(|p| p[2] > 0.0),
        "no trunk ever near the camera: {patched:?}"
    );
    // Measured (2026-12-09): the tiles' trunks are 126 to 264 as one or
    // two tiles are in; the patches' 98 to 135, whatever is in. The tiles
    // here are a few patches wide, so most of one is near the camera
    let most = |marks: &[[f64; 4]]| marks.iter().map(|m| m[1]).fold(0.0, f64::max);
    assert!(
        most(&patched) < 0.6 * most(&whole),
        "the trunks follow the tiles in: {patched:?} against {whole:?}"
    );
}

/// Where a trunk may stand from a camera that hasn't moved, once the
/// patches past reach are gone (#2382): the pines' reach (25 m), the lead
/// (64), the keep (32), and a 64 m patch's diagonal (a patch is weighed by
/// its nearest tree).
const SETTLED: f64 = 25.0 + 64.0 + 32.0 + 64.0 * std::f64::consts::SQRT_2;

/// Stream Flight in `dir` with three times its pines, handing over to
/// impostors 25 m off, and `scripts/stream_settle.rhai` in place of its flight, in a
/// free-running `flint play` (a small window that never takes the
/// keyboard). `baked`: the pine is the fixtures' GLB, copied beside the
/// recipe, whose impostor bakes; otherwise the bare name `pine`, which
/// names no file from `dir` and keeps its trees meshes at every distance.
/// `save`: the recipe written over with a taller one when the script
/// asks, and the run stopped four marks after the watch built the tile
/// again. The script's marks, `[frame, trunks, farthest]`, in order, with
/// the index of the first after the rebuild's line (`None`: no rebuild),
/// and stderr; `None` without a GPU.
fn play_settle(
    dir: &Path,
    baked: bool,
    save: bool,
) -> Option<(Vec<[f64; 3]>, Option<usize>, String)> {
    use std::io::{BufRead, BufReader};
    use std::process::Stdio;
    let fixtures = repo().join("tests/fixtures/scenes/terrain");
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let scene = std::fs::read_to_string(fixtures.join("stream_flight.scene.toml"))
        .unwrap()
        .replace("stream_flight.rhai", "stream_settle.rhai");
    std::fs::write(dir.join("stream_settle.scene.toml"), scene).unwrap();
    let script = std::fs::read_to_string(fixtures.join("scripts/stream_settle.rhai")).unwrap();
    let script = if save {
        script.replace("let saves = false;", "let saves = true;")
    } else {
        script
    };
    std::fs::write(dir.join("scripts/stream_settle.rhai"), script).unwrap();
    let recipe = std::fs::read_to_string(fixtures.join("stream.terrain.toml")).unwrap();
    let collider = "collider = { radius = 0.4, height = 6.0 }";
    assert!(recipe.contains(collider));
    // Three times the wood, so far more trees stand past reach than the
    // streamer's 64 a frame
    assert!(recipe.contains("density = 0.004"));
    let recipe = recipe
        .replace(
            collider,
            &format!("{collider}\nimpostor = {{ distance = 20.0, fade = 5.0 }}"),
        )
        .replace("density = 0.004", "density = 0.012");
    let recipe = if baked {
        std::fs::copy(
            repo().join("tests/fixtures/scenes/models/pine.glb"),
            dir.join("pine.glb"),
        )
        .unwrap();
        assert!(recipe.contains("model = \"pine\""));
        recipe.replace("model = \"pine\"", "model = \"pine.glb\"")
    } else {
        recipe
    };
    let taller = recipe.replace("height_scale = 120.0", "height_scale = 180.0");
    assert_ne!(recipe, taller);
    let recipe_path = dir.join("stream.terrain.toml");
    std::fs::write(&recipe_path, &recipe).unwrap();

    let listed = Command::new(FLINT)
        .args(["render", "--list-gpus", "--json"])
        .output()
        .expect("run flint");
    let gpus: Value = serde_json::from_slice(&listed.stdout).unwrap_or(Value::Null);
    if !gpus["adapters"].as_array().is_some_and(|a| !a.is_empty()) {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter to play Stream Flight on");
        return None;
    }
    let mut child = Command::new(FLINT)
        .current_dir(repo())
        .env(
            "RUST_LOG",
            "warn,script=info,player=info,flint_terrain=info",
        )
        .arg("play")
        .arg(dir.join("stream_settle.scene.toml"))
        .args(["--no-activate", "--width", "320", "--height", "180"])
        .args(["--exit-after", "60"])
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .spawn()
        .expect("run flint");
    let mut log = String::new();
    let mut marks = Vec::new();
    let mut rebuilt = None;
    for line in BufReader::new(child.stderr.take().unwrap()).lines() {
        let line = line.unwrap();
        log.push_str(&line);
        log.push('\n');
        if line.contains("save the recipe now") {
            std::fs::write(&recipe_path, &taller).unwrap();
        } else if line.contains("' rebuilt from") {
            rebuilt.get_or_insert(marks.len());
        } else if let Some(at) = line.find("[stream_settle] ") {
            let (frame, values) = line[at + 16..].split_once(' ').unwrap();
            let values: Vec<f64> = values
                .trim_matches(|c| c == '[' || c == ']')
                .split(',')
                .map(|v| v.trim().parse().unwrap())
                .collect();
            marks.push([frame.parse().unwrap(), values[0], values[1]]);
            if rebuilt.is_some_and(|r| marks.len() >= r + 4) {
                let _ = child.kill();
                break;
            }
        }
    }
    let status = child.wait().unwrap();
    assert!(save || status.success(), "{log}");
    assert!(marks.len() >= 2, "the script never ran: {log}");
    Some((marks, rebuilt, log))
}

/// #2382: a streamed tile in at the load, its forest past reach of the
/// camera, has no trunk past where the streamer keeps a patch on the
/// frame after the load, in a free-running player, whose streamer paces
/// what it despawns (a stepped clock never did). The bind spawns only the
/// patches the camera wants and hands the rest over; until then it spawned
/// every tree and the streamer took those past reach away 64 a frame,
/// which took SkiMountain's mountain minutes at 3 fps.
#[test]
fn a_streamed_tiles_forest_from_the_load_is_its_patches_near_the_camera_from_the_first_frame() {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_settle_load");
    let _ = std::fs::remove_dir_all(&tmp);
    let Some((marks, _, log)) = play_settle(&tmp.join("baked"), true, false) else {
        return;
    };
    let [frame, trunks, farthest] = marks[0];
    assert_eq!(frame, 0.0);
    assert!(trunks > 0.0, "no trunk near the camera: {log}");
    assert!(
        farthest <= SETTLED,
        "a trunk {farthest} m off on the first frame: {log}"
    );
    // ...and none comes or goes while the camera stands still
    assert!(marks.iter().all(|m| m[1] == trunks), "{marks:?}");
    assert!(
        log.contains("trees spawned within reach of the camera"),
        "{log}"
    );

    // A pine with no impostor is a mesh at every distance: all the tile's
    // trunks stand from the first frame, as a spawned tree whose `lod` the
    // bind takes off always did, and stay
    let Some((whole, _, log)) = play_settle(&tmp.join("meshes"), false, false) else {
        return;
    };
    assert!(log.contains("has no impostor"), "{log}");
    assert!(whole[0][2] > SETTLED, "{whole:?}");
    assert!(whole[0][1] > trunks, "{whole:?}");
    assert!(whole.iter().all(|m| m[1] == whole[0][1]), "{whole:?}");
}

/// #2382: the same after the recipe is saved in play: the watch builds the
/// tile in again with every tree, and the frame after it the streamer has
/// let every patch past reach go at once.
#[test]
fn a_streamed_tiles_forest_rebuilt_from_a_saved_recipe_is_its_patches_near_the_camera_the_frame_after(
) {
    let tmp = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_settle_save");
    let _ = std::fs::remove_dir_all(&tmp);
    let Some((marks, rebuilt, log)) = play_settle(&tmp, true, true) else {
        return;
    };
    let rebuilt = rebuilt.unwrap_or_else(|| panic!("the tile was never built again: {log}"));
    assert!(
        marks[..rebuilt].iter().all(|m| m[2] <= SETTLED),
        "{marks:?}"
    );
    // The frame of the rebuild has the tile's whole forest; the next, its
    // patches near the camera alone, and nothing more goes after it
    assert!(marks[rebuilt][2] > SETTLED, "{marks:?}\n{log}");
    let settled = &marks[rebuilt + 1..];
    assert!(settled.iter().all(|m| m[2] <= SETTLED), "{marks:?}\n{log}");
    assert!(
        settled.iter().all(|m| m[1] == settled[0][1]),
        "the forest thinned over frames: {marks:?}"
    );
    assert!(settled[0][1] < marks[rebuilt][1], "{marks:?}");
}

const TRACKS: &str = "tests/fixtures/scenes/terrain/stream_tracks.scene.toml";

/// Stream Tracks drawn at 0 s and 26 s of its scripts' time, with `extra`
/// flags, as PNG bytes; `None` without a GPU.
fn tracks_moments(name: &str, extra: &[&str]) -> Option<[Vec<u8>; 2]> {
    let listed = Command::new(FLINT)
        .args(["render", "--list-gpus", "--json"])
        .output()
        .expect("run flint");
    let gpus: Value = serde_json::from_slice(&listed.stdout).unwrap_or(Value::Null);
    if !gpus["adapters"].as_array().is_some_and(|a| !a.is_empty()) {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter to draw Stream Tracks on");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_tracks");
    std::fs::create_dir_all(&dir).unwrap();
    let out_png = dir.join(format!("{name}.png"));
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["render", TRACKS, "--output"])
        .arg(&out_png)
        .args(["--width", "320", "--height", "180", "--no-grid"])
        .args(["--scripts", "--time", "0,26"])
        .args(extra)
        .output()
        .expect("run flint");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("script error"), "{stderr}");
    Some([0, 1].map(|i| std::fs::read(dir.join(format!("{name}_{i:04}.png"))).unwrap()))
}

/// #1987: a tile's tracks are kept while it is out and drawn again when it
/// comes back. Stream Tracks presses a zig-zag into the west tile at the
/// start; its camera flies east until that tile goes (past its 125 m) and
/// back to where it started. The frame at 26 s is the frame at 0 to the
/// byte, and the same flight with no tracks (the skier's script off) is
/// another frame, so the tracks are in both.
#[test]
fn a_tiles_tracks_are_drawn_again_when_it_streams_back_in() {
    let Some([start, back]) = tracks_moments("tracks", &[]) else {
        return;
    };
    assert!(start == back, "the tile came back without its tracks");
    let Some([bare, _]) = tracks_moments("bare", &["--set", "skier.script.enabled=false"]) else {
        return;
    };
    let (start, bare) = (
        image::load_from_memory(&start).unwrap().to_rgb8(),
        image::load_from_memory(&bare).unwrap().to_rgb8(),
    );
    let marked = start
        .pixels()
        .zip(bare.pixels())
        .filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 8))
        .count();
    assert!(marked > 500, "only {marked} pixels show the tracks");
}

/// The tracks golden's slope (`packages/terrain/goldens/scenes/tracks.scene.toml`)
/// drawn looking at `target` from 20 m, as RGB; `None` with no GPU.
fn golden_tracks_at(name: &str, target: &str, extra: &[&str]) -> Option<image::RgbImage> {
    let listed = Command::new(FLINT)
        .args(["render", "--list-gpus", "--json"])
        .output()
        .expect("run flint");
    let gpus: Value = serde_json::from_slice(&listed.stdout).unwrap_or(Value::Null);
    if !gpus["adapters"].as_array().is_some_and(|a| !a.is_empty()) {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter to draw the tracks on");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("golden_tracks");
    std::fs::create_dir_all(&dir).unwrap();
    let out_png = dir.join(format!("{name}.png"));
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args([
            "render",
            "packages/terrain/goldens/scenes/tracks.scene.toml",
        ])
        .args(["--scripts", "--no-grid", "--target", target])
        .args(["--distance", "20", "--pitch", "30", "--yaw", "160"])
        .args(["--width", "640", "--height", "360", "--output"])
        .arg(&out_png)
        .args(extra)
        .output()
        .expect("run flint");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("script error"), "{stderr}");
    Some(image::open(&out_png).unwrap().to_rgb8())
}

/// #2274: snow with tracks somewhere on it, but none near where the camera
/// looks, is the snow with none, to the byte. Its chunks with no page near
/// draw through the plain stages, and a pixel of a tracked chunk that reads
/// nothing is shaded as the plain stage shades it. Until then every pixel
/// of a terrain with any page went through the tracked stage, and a pixel
/// here came out a level apart. The same slope looked at down its carve
/// shows the grooves, so its tracks were there to draw.
#[test]
fn snow_with_tracks_elsewhere_is_the_snow_with_none_to_the_byte() {
    let bare = ["--set", "skiers.script.enabled=false"];
    let Some(carve) = golden_tracks_at("carve", "10,3,-38", &[]) else {
        return;
    };
    let carve_bare = golden_tracks_at("carve_bare", "10,3,-38", &bare).unwrap();
    let marked = pixels_apart(&carve, &carve_bare);
    assert!(marked > 500, "only {marked} pixels show the tracks");
    let away = golden_tracks_at("away", "-40,3,-38", &[]).unwrap();
    let away_bare = golden_tracks_at("away_bare", "-40,3,-38", &bare).unwrap();
    let moved = away
        .pixels()
        .zip(away_bare.pixels())
        .filter(|(a, b)| a != b)
        .count();
    assert_eq!(moved, 0, "{moved} pixels with no track near moved");
}

/// Stream Tracks' first frame as `flint playtest --render` draws it, as RGB.
fn tracks_played(name: &str) -> image::RgbImage {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_tracks");
    std::fs::create_dir_all(&dir).unwrap();
    let out_png = dir.join(format!("{name}.png"));
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["playtest", TRACKS, "--render", "--screenshot"])
        .arg(&out_png)
        .args(["--width", "320", "--height", "180"])
        .args(["--screenshot-at", "0", "--exit-after", "0.5"])
        .output()
        .expect("run flint");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("script error"), "{stderr}");
    image::open(&out_png).unwrap().to_rgb8()
}

/// Pixels of `a` and `b` more than 8 levels apart in any channel.
fn pixels_apart(a: &image::RgbImage, b: &image::RgbImage) -> usize {
    a.pixels()
        .zip(b.pixels())
        .filter(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 8))
        .count()
}

/// #2288: a rendered playtest draws a script's stamps, as `flint render
/// --scripts` does. Its stages are lent the offscreen GPU, so the terrain
/// uploads the pages the skier's grooves dirtied; they were lent the
/// window's, which a playtest hasn't, and the snow stayed untouched. Its
/// first frame is `flint render`'s at 0, and the same flight with no
/// tracks is another frame.
#[test]
fn a_rendered_playtest_draws_the_tracks_flint_render_draws() {
    let Some([rendered, _]) = tracks_moments("rendered", &[]) else {
        return;
    };
    let Some([bare, _]) = tracks_moments("rendered_bare", &["--set", "skier.script.enabled=false"])
    else {
        return;
    };
    let rendered = image::load_from_memory(&rendered).unwrap().to_rgb8();
    let bare = image::load_from_memory(&bare).unwrap().to_rgb8();
    let played = tracks_played("played");
    let marked = pixels_apart(&played, &bare);
    assert!(marked > 500, "only {marked} pixels show the tracks");
    // Its first frame, as flint render's at 0: the stamps of the scripts'
    // on_init drawn in the frame after them, not one later (the tracked
    // pipelines are built at the sync, which the player runs after its
    // renderer's prepare)
    let apart = pixels_apart(&played, &rendered);
    assert_eq!(
        apart, 0,
        "pixels apart from flint render's frame ({marked} mark the tracks)"
    );
}

const STAND_IN_TRACKS: &str = "tests/fixtures/scenes/terrain/stand_in_tracks.scene.toml";

/// Stand-In Tracks drawn at 2 s of its scripts' time (the camera on the
/// east ridge, the west tile out), with `extra` flags, as RGB; `None`
/// without a GPU.
fn stand_in_moment(name: &str, extra: &[&str]) -> Option<image::RgbImage> {
    let listed = Command::new(FLINT)
        .args(["render", "--list-gpus", "--json"])
        .output()
        .expect("run flint");
    let gpus: Value = serde_json::from_slice(&listed.stdout).unwrap_or(Value::Null);
    if !gpus["adapters"].as_array().is_some_and(|a| !a.is_empty()) {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter to draw Stand-In Tracks on");
        return None;
    }
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stand_in_tracks");
    std::fs::create_dir_all(&dir).unwrap();
    let out_png = dir.join(format!("{name}.png"));
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["render", STAND_IN_TRACKS, "--output"])
        .arg(&out_png)
        .args(["--width", "640", "--height", "360", "--no-grid"])
        .args(["--scripts", "--time", "0,2"])
        .args(extra)
        .output()
        .expect("run flint");
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(out.status.success(), "{stderr}");
    assert!(!stderr.contains("script error"), "{stderr}");
    Some(
        image::open(dir.join(format!("{name}_0001.png")))
            .unwrap()
            .to_rgb8(),
    )
}

/// The pixels where `a` and `b` are more than 8 levels apart.
fn marks(a: &image::RgbImage, b: &image::RgbImage) -> Vec<bool> {
    a.pixels()
        .zip(b.pixels())
        .map(|(a, b)| a.0.iter().zip(b.0).any(|(x, y)| x.abs_diff(y) > 8))
        .collect()
}

/// #2272: a tile streamed out leaves its tracks on its stand-in. Stand-In
/// Tracks presses Stream Tracks' zig-zag into the west tile at the start,
/// then puts the camera on the east ridge, from where the west tile is
/// out, looking back at the grooves. The stand-in draws them: the frame
/// differs from the same view with no tracks, in the place the frame with
/// the tile kept in (its load radius 2 km) differs from its own. Before,
/// the stand-in drew through the plain stages and the two frames were one.
#[test]
fn a_tile_streamed_out_leaves_its_tracks_on_its_stand_in() {
    let Some(out) = stand_in_moment("out", &[]) else {
        return;
    };
    let off = ["--set", "skier.script.enabled=false"];
    let kept = ["--set", "stream_0_1.terrain.load_radius=2000"];
    let bare = stand_in_moment("out_bare", &off).unwrap();
    let tile = stand_in_moment("kept", &kept).unwrap();
    let tile_bare = stand_in_moment("kept_bare", &[kept, off].concat()).unwrap();
    // The west tile was out: what drew the valley is the stand-in, coarser
    // than the tile
    let shape = marks(&bare, &tile_bare).iter().filter(|m| **m).count();
    assert!(shape > 0, "the west tile was in: the frames are one");
    let on_stand_in = marks(&out, &bare);
    let on_tile = marks(&tile, &tile_bare);
    let marked = on_stand_in.iter().filter(|m| **m).count();
    let tile_marked = on_tile.iter().filter(|m| **m).count();
    assert!(
        marked > 300,
        "only {marked} pixels show the tracks on the stand-in ({tile_marked} on the tile)"
    );
    // Where the tile drew them. Not pixel for pixel: the stand-in is the
    // tile's grid at a quarter (32 m cells on this ridged recipe), so a
    // groove lands a few pixels off, and the tile's ridges hide legs of
    // the zig-zag the smoother stand-in shows. Measured (2026-12-15, RTX):
    // the stand-in's marks x 221..413, y 144..285, centre (319, 216); the
    // tile's x 218..413, y 141..291, centre (305, 204).
    let (a, b) = (
        spread(&on_stand_in, out.width()),
        spread(&on_tile, out.width()),
    );
    for (axis, (lo, hi)) in [(0, (a.lo[0], a.hi[0])), (1, (a.lo[1], a.hi[1]))] {
        assert!(
            lo + 16.0 >= b.lo[axis] && hi <= b.hi[axis] + 16.0,
            "the stand-in's tracks run {lo}..{hi} on axis {axis}, the tile's {}..{}",
            b.lo[axis],
            b.hi[axis]
        );
    }
    let off = ((a.mid[0] - b.mid[0]).powi(2) + (a.mid[1] - b.mid[1]).powi(2)).sqrt();
    assert!(
        off < 32.0,
        "the stand-in's tracks centre at {:?}, the tile's at {:?}",
        a.mid,
        b.mid
    );
}

/// Where marked pixels lie: their extent and centre.
struct Spread {
    lo: [f32; 2],
    hi: [f32; 2],
    mid: [f32; 2],
}

fn spread(marks: &[bool], width: u32) -> Spread {
    let at: Vec<[f32; 2]> = marks
        .iter()
        .enumerate()
        .filter(|(_, m)| **m)
        .map(|(n, _)| [(n as u32 % width) as f32, (n as u32 / width) as f32])
        .collect();
    let n = at.len().max(1) as f32;
    let fold =
        |f: fn(f32, f32) -> f32, from: f32| [0, 1].map(|i| at.iter().map(|p| p[i]).fold(from, f));
    Spread {
        lo: fold(f32::min, f32::INFINITY),
        hi: fold(f32::max, f32::NEG_INFINITY),
        mid: [0, 1].map(|i| at.iter().map(|p| p[i]).sum::<f32>() / n),
    }
}

/// #1987: a playtest reads a track where it was pressed whether its tile
/// is in or not: the field is the CPU's, kept while the tile is out
/// (`track_keep`, default on). Read at the start, at 11.5 s (the camera
/// at x 720, the west tile out) and at 25 s (back).
#[test]
fn a_tracks_depth_is_read_the_same_with_its_tile_in_out_and_back() {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_tracks");
    std::fs::create_dir_all(&dir).unwrap();
    let test_script = dir.join("read_tracks.rhai");
    std::fs::write(
        &test_script,
        r#"
fn read(key) {
    // Halfway along the first groove, from (100, 354) to (130, 362)
    test_log(key, terrain_track(115.0, 358.0).depth);
}

fn on_update() {
    let t = total_time();
    if t < 0.5 { read("home"); }
    if t > 11.4 && t < 11.6 { read("away"); }
    if t > 25.0 { read("back"); }
}
"#,
    )
    .unwrap();
    let out = Command::new(FLINT)
        .current_dir(repo())
        .args(["--json", "playtest", TRACKS, "--exit-after", "25.5"])
        .arg("--test-script")
        .arg(&test_script)
        .output()
        .expect("run flint");
    assert!(
        out.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let report: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    let log = &report["log"];
    let depth = |k: &str| {
        log[k]
            .as_f64()
            .unwrap_or_else(|| panic!("no {k}: {report:#}"))
    };
    let home = depth("home");
    assert!(home > 0.1, "the groove's middle is {home} m deep");
    assert_eq!(depth("away"), home, "read with the tile out");
    assert_eq!(depth("back"), home, "read with the tile back");
}

/// #2279: a streamed tile's rock goes and comes back with it. Stream Rock
/// (`tests/fixtures/scenes/terrain/stream_rock.scene.toml`): four 128 m
/// tiles, in within 50 m, and a red fin across the south-west one, which
/// the camera looks at, flies away from to the far corner (where the
/// fin's tile is out) and comes back to. Measured (2026-12-12): before,
/// a ray across the fin's line meets its face 18.508 m on and its 13
/// pieces stand; away, nothing meets the ray and no piece stands, but the
/// rule's mesh entity is there (drawn past the load radius); back, the
/// same as before, to the bit; two runs read alike.
#[test]
fn a_tiles_rock_and_its_colliders_go_and_come_back_with_it() {
    let scene = Path::new("tests/fixtures/scenes/terrain/stream_rock.scene.toml");
    let first = playtest_report(scene);
    assert!(first == playtest_report(scene), "two runs differ");
    let report: Value = serde_json::from_slice(&first).expect("one JSON document");
    assert_eq!(report["passed"], true, "{report:#}");
    let log = &report["log"];
    let [near, away, back] = ["near", "away", "back"].map(|k| log[k].clone());
    assert!(
        near[0].as_f64().unwrap() > 0.0,
        "no fin across the ray: {log}"
    );
    assert!(near[1].as_i64().unwrap() > 0, "no piece stands: {log}");
    assert_eq!(near[2], true, "{log}");
    assert_eq!(
        away,
        serde_json::json!([-1.0, 0, true]),
        "the rock stayed: {log}"
    );
    assert_eq!(back, near, "not the rock it was: {log}");
}

/// #2279: a tile left out draws its rock, as its stand-in stands. Stream
/// Rock from 220 m south-west of the fin, past every tile's load radius:
/// the bind leaves all four out, and the fin's red is in the picture.
#[test]
fn a_tile_left_out_still_draws_its_rock() {
    let out_png = Path::new(env!("CARGO_TARGET_TMPDIR")).join("stream_rock_far.png");
    let out = Command::new(FLINT)
        .current_dir(repo())
        .env("RUST_LOG", "flint_terrain=info")
        .args([
            "render",
            "tests/fixtures/scenes/terrain/stream_rock.scene.toml",
            "--output",
            out_png.to_str().unwrap(),
            "--width",
            "320",
            "--height",
            "180",
            "--target",
            "64,4,64",
            "--distance",
            "220",
            "--pitch",
            "20",
            "--yaw",
            "225",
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
        text.contains("4 terrain tiles left to stream in drawn as stand-ins"),
        "{text}"
    );
    assert!(
        text.contains("Terrain 'rock_0_0' rock: wall 13 (0 spawned here, 1 meshes"),
        "its pieces aren't spawned, its mesh is: {text}"
    );
    let image = image::open(&out_png).unwrap().to_rgb8();
    let red = image
        .pixels()
        .filter(|p| p[0] > 100 && p[1] < 50 && p[2] < 50)
        .count();
    // Measured: 219 of the 57,600 (the fin's 76 m, 220 m off)
    assert!(red > 100, "the fin isn't drawn: {red} red pixels");
}
