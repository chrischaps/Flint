//! A range in tiles in a playtest (#1888): a ball rolled across the corner
//! where four tiles meet reads one ground and rolls one path.
//!
//! The recipe is the terrain package's golden range
//! (`packages/terrain/goldens/scenes/range.terrain.toml`: 4 km, cut 2 x 2
//! into 2048 m tiles), copied into a game. The same ball is let go a little
//! uphill of the corner twice: on the four tiles, and on the range drawn
//! whole as one terrain (the recipe without `tile`). Its run down through
//! the corner, and on along the seam below it, must read a ground with no
//! step at either border (`terrain_height`, `terrain_normal`), and must be
//! the whole range's run: a seam that caught the ball, or a collider edge
//! it bumped on, would part the two paths where it crossed.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Command;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Where the scene puts the range's first corner: the four tiles meet at
/// the world's origin.
const CORNER: f32 = -2048.0;

/// Where the ball is let go: on the fall line above the corner (traced up
/// from it on the bake), so it runs down through it.
const START: [f32; 2] = [-5.0, -0.6];

/// The ball's script: when it crosses each border, what the ground reads
/// either side of it there, and where it is and how fast it goes on the
/// clock. Every reading is the game's own clock and contacts, so two runs
/// log alike.
const BALL: &str = r#"
let crossed_x = false;
let crossed_z = false;
let marks = 0;
let last_speed = -1.0;
let last_vy = 0.0;
let worst_loss = 0.0;
let worst_kick = 0.0;
let worst_seam_loss = 0.0;
let worst_seam_kick = 0.0;

fn r4(x) {
    (x * 10000.0).round() / 10000.0
}

// The ground just either side of a border at (x, z): its height and its
// normal's largest difference, a millimetre apart across it
fn seam(name, ax, az, bx, bz) {
    let step = abs(terrain_height(ax, az) - terrain_height(bx, bz));
    let a = terrain_normal(ax, az);
    let b = terrain_normal(bx, bz);
    let turn = max(abs(a.x - b.x), max(abs(a.y - b.y), abs(a.z - b.z)));
    test_log(name + "_height_step", step);
    test_log(name + "_normal_step", turn);
}

fn on_update() {
    let me = self_entity();
    let p = get_position(me);
    let v = get_velocity(me);
    let speed = sqrt(v.x * v.x + v.y * v.y + v.z * v.z);
    // A frame's loss of speed and upward kick: what a catch or a bump on
    // an edge would be, near a border (within a metre) and anywhere
    if last_speed >= 0.0 {
        let loss = last_speed - speed;
        let kick = v.y - last_vy;
        let near = abs(p.x) < 1.0 || abs(p.z) < 1.0;
        worst_loss = max(worst_loss, loss);
        worst_kick = max(worst_kick, kick);
        if near {
            worst_seam_loss = max(worst_seam_loss, loss);
            worst_seam_kick = max(worst_seam_kick, kick);
        }
    }
    last_speed = speed;
    last_vy = v.y;
    if !crossed_x && p.x > 0.0 {
        crossed_x = true;
        test_log("x_at", r4(total_time()));
        test_log("x_z", r4(p.z));
        seam("x", -0.0005, p.z, 0.0005, p.z);
    }
    if !crossed_z && p.z > 0.0 {
        crossed_z = true;
        test_log("z_at", r4(total_time()));
        seam("z", p.x, -0.0005, p.x, 0.0005);
    }
    // Where it is at 1, 2, 3 and 4 s
    if marks < 4 && total_time() >= (marks + 1).to_float() {
        marks += 1;
        let key = "at_" + marks;
        test_log(key, [r4(p.x), r4(p.y), r4(p.z), r4(speed)]);
        test_log(key + "_above", r4(p.y - terrain_height(p.x, p.z)));
    }
    if total_time() >= 4.2 {
        test_log("worst_loss", r4(worst_loss));
        test_log("worst_kick", r4(worst_kick));
        test_log("worst_seam_loss", r4(worst_seam_loss));
        test_log("worst_seam_kick", r4(worst_seam_kick));
        test_pass();
    }
}
"#;

/// A game holding the golden range's recipe, its ball and its script, in a
/// folder of its own a test (they run side by side).
fn game(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_range_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::copy(
        repo().join("packages/terrain/goldens/scenes/range.terrain.toml"),
        dir.join("range.terrain.toml"),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/ball.rhai"), BALL).unwrap();
    dir
}

/// The range's height at world (x, z), as the bake makes it: where the
/// ball is put, 1.8 m over it (a dynamic body starts where the scene says).
fn ground(dir: &Path, x: f32, z: f32) -> f32 {
    let source = flint_terrain::source::SpecSource::read(&dir.join("range.terrain.toml")).unwrap();
    let spec = &source.spec;
    let maps = flint_terrain::bake(spec, spec.seed.value);
    let n = maps.resolution;
    let map = flint_terrain::Heightmap::from_raw(maps.png_heights(), n, n);
    let size = spec.geometry.width;
    map.sample((x - CORNER) / size, (z - CORNER) / size) * spec.geometry.height_scale
}

/// The scene: the range as four tiles, or (`tiles` false) whole; the ball.
fn scene(tiles: bool, ball: [f32; 3]) -> String {
    let terrain = |name: &str, tile: Option<[u32; 2]>| {
        let tile = tile.map_or(String::new(), |[c, r]| format!("tile = [{c}, {r}]\n"));
        format!(
            "[entities.{name}]\narchetype = \"terrain\"\n\
             [entities.{name}.transform]\nposition = [{CORNER}, 0, {CORNER}]\n\
             [entities.{name}.terrain]\nspec = \"range.terrain.toml\"\n{tile}\n"
        )
    };
    let land = if tiles {
        [
            ("sw", [0, 0]),
            ("se", [1, 0]),
            ("nw", [0, 1]),
            ("ne", [1, 1]),
        ]
        .iter()
        .map(|(n, t)| terrain(&format!("range_{n}"), Some(*t)))
        .collect::<String>()
    } else {
        terrain("range", None)
    };
    format!(
        "[scene]\nname = \"Range Roll\"\n\n{land}\
         [entities.ball]\n[entities.ball.transform]\nposition = [{}, {}, {}]\n\
         [entities.ball.rigidbody]\nbody_type = \"dynamic\"\nmass = 80.0\nccd = true\n\
         [entities.ball.collider]\nshape = \"sphere\"\nsize = [1.0, 1.0, 1.0]\nfriction = 0.3\n\
         [entities.ball.script]\nsource = \"ball.rhai\"\n",
        ball[0], ball[1], ball[2]
    )
}

/// Play `scene` in `dir` and hand back the report's log.
fn roll(dir: &Path, name: &str, scene: &str) -> serde_json::Map<String, Value> {
    std::fs::write(dir.join(name), scene).unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args([
            "--json",
            "playtest",
            name,
            "--schemas",
            &schemas,
            "--timeout",
            "6",
        ])
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let report: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "one JSON document ({e}):\n{stdout}\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    assert_eq!(report["passed"], true, "{report:#}");
    report["log"].as_object().cloned().expect("the ball's log")
}

fn num(log: &serde_json::Map<String, Value>, key: &str) -> f64 {
    log.get(key)
        .and_then(Value::as_f64)
        .unwrap_or_else(|| panic!("{key} not logged: {log:?}"))
}

fn at(log: &serde_json::Map<String, Value>, key: &str) -> [f64; 4] {
    let a = log[key]
        .as_array()
        .unwrap_or_else(|| panic!("{key}: {log:?}"));
    std::array::from_fn(|i| a[i].as_f64().unwrap())
}

/// Measured (2026-11-29): the ball crosses z = 0 at 0.85 s (4.5 m west of
/// the corner) and x = 0 at 2.05 s (3.4 m north of it), on the frame the
/// whole range's ball does, and is within 0.2 mm of it at 3 s and 2 mm at
/// 4 s, 70 m on at 17.6 m/s. The ground a millimetre either side of each
/// border reads the slope's own millimetre of height and normals equal to
/// 5e-5.
#[test]
fn a_ball_rolled_across_the_corner_of_four_tiles_reads_one_ground_and_rolls_the_ranges_path() {
    let dir = game("roll");
    let ball = [START[0], ground(&dir, START[0], START[1]) + 1.8, START[1]];
    let tiled = roll(&dir, "tiles.scene.toml", &scene(true, ball));
    let whole = roll(&dir, "whole.scene.toml", &scene(false, ball));

    // It ran from the south-west tile over both borders, near the corner,
    // into the north-east one, crossing each on the frame the whole
    // range's ball does
    for log in [&tiled, &whole] {
        assert!(num(log, "z_at") < 2.0, "never crossed z = 0: {log:?}");
        assert!(num(log, "x_at") < 3.0, "never crossed x = 0: {log:?}");
        assert!(
            num(log, "x_z").abs() < 6.0,
            "crossed x = 0 far from the corner: {log:?}"
        );
        assert!(
            at(log, "at_4")[0] > 0.0 && at(log, "at_4")[2] > 0.0,
            "{log:?}"
        );
    }
    for crossing in ["z_at", "x_at"] {
        assert_eq!(num(&tiled, crossing), num(&whole, crossing), "{crossing}");
    }

    // The ground reads one surface across each border: a millimetre either
    // side of it, the height parts by the slope's own millimetre (about 1
    // in 1 here) and the normal not at all
    for border in ["x", "z"] {
        let step = num(&tiled, &format!("{border}_height_step"));
        let turn = num(&tiled, &format!("{border}_normal_step"));
        assert!(step < 2e-3, "{border} = 0: the height steps {step} m");
        assert!(turn < 1e-3, "{border} = 0: the normal turns {turn}");
    }

    // ...and the ball rolls the whole range's path through it: no catch, no
    // hop at an edge the four colliders share, no frame's loss of speed or
    // upward kick near a border that the one collider didn't give it too
    for (t, within) in [
        ("at_1", 0.01),
        ("at_2", 0.01),
        ("at_3", 0.01),
        ("at_4", 0.05),
    ] {
        let (a, b) = (at(&tiled, t), at(&whole, t));
        let apart = ((a[0] - b[0]).powi(2) + (a[1] - b[1]).powi(2) + (a[2] - b[2]).powi(2)).sqrt();
        assert!(
            apart < within,
            "{t}: {apart} m from the whole range's ball ({a:?} against {b:?})"
        );
        assert!(
            (a[3] - b[3]).abs() < 0.005 * b[3].max(1.0),
            "{t}: {} m/s against the whole range's {}",
            a[3],
            b[3]
        );
        let (over, whole_over) = (
            num(&tiled, &format!("{t}_above")),
            num(&whole, &format!("{t}_above")),
        );
        assert!(
            (over - whole_over).abs() < 0.01,
            "{t}: the ball's centre {over} m over the snow, the whole range's {whole_over}"
        );
    }
    for worst in ["worst_seam_loss", "worst_seam_kick"] {
        let (a, b) = (num(&tiled, worst), num(&whole, worst));
        assert!(
            (a - b).abs() < 0.01,
            "{worst}: {a} on the tiles, {b} on the whole range"
        );
    }
}

/// The golden range's four tiles draw what the range drawn whole draws
/// (#1922), from the golden `terrain-range-above`'s camera at 1280 x 720
/// with distance LOD on, lit and in the unlit view (the splat's albedo):
/// no pixel more than 2 levels apart. A skirt hung under a tile's border
/// met the ground beside it at one depth, and 1.5 km off one depth step is
/// metres, so the first drawn won the pixel: 103 single pixels on the
/// borders, a skirt's upright face picking its layers' mips unlike the
/// ground's. Skirts draw a few depth steps deeper now. Skips without a GPU.
#[test]
fn the_tiles_draw_the_range_drawn_whole_within_two_levels() {
    let golden = repo().join("packages/terrain/goldens/scenes");
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("terrain_range_cli")
        .join("draw");
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    // The golden scene, its recipe named where it lies (its layers are
    // paths from there), and the same scene with the range as one terrain
    let recipe = golden.join("range.terrain.toml");
    let recipe = recipe.to_string_lossy().replace('\\', "/");
    let tiles = std::fs::read_to_string(golden.join("range.scene.toml"))
        .unwrap()
        .replace(
            "spec = \"range.terrain.toml\"",
            &format!("spec = \"{recipe}\""),
        );
    let head = tiles.split("[entities.range_sw]").next().unwrap();
    let whole = format!(
        "{head}[entities.range]\narchetype = \"terrain\"\n\
         [entities.range.transform]\nposition = [{CORNER}, 0, {CORNER}]\n\
         [entities.range.terrain]\nspec = \"{recipe}\"\nlod_distance = 160.0\n"
    );
    assert_eq!(tiles.matches("lod_distance = 160.0").count(), 4);
    std::fs::write(dir.join("tiles.scene.toml"), &tiles).unwrap();
    std::fs::write(dir.join("whole.scene.toml"), &whole).unwrap();

    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let draw = |scene: &str, view: &[&str]| -> Option<image::RgbImage> {
        let png = dir.join(scene.replace(".scene.toml", &format!("{}.png", view.len())));
        let mut args = vec![
            "render",
            scene,
            "--schemas",
            &schemas,
            "--no-grid",
            "--width",
            "1280",
            "--height",
            "720",
        ];
        args.extend_from_slice(view);
        let png_arg = png.to_string_lossy().into_owned();
        args.extend_from_slice(&["--output", &png_arg]);
        let o = Command::new(FLINT)
            .current_dir(&dir)
            .args(&args)
            .output()
            .expect("run flint");
        let stderr = String::from_utf8_lossy(&o.stderr);
        if !o.status.success() && stderr.contains("headless render context") {
            eprintln!("no GPU adapter: skipped");
            return None;
        }
        assert!(o.status.success(), "{stderr}");
        Some(image::open(&png).unwrap().to_rgb8())
    };
    for view in [&[][..], &["--debug-mode", "unlit"][..]] {
        let (Some(a), Some(b)) = (
            draw("tiles.scene.toml", view),
            draw("whole.scene.toml", view),
        ) else {
            return;
        };
        let apart: Vec<(u32, u32, u8)> = a
            .enumerate_pixels()
            .filter_map(|(x, y, p)| {
                let q = b.get_pixel(x, y);
                let d = (0..3).map(|c| p[c].abs_diff(q[c])).max().unwrap();
                (d > 2).then_some((x, y, d))
            })
            .collect();
        assert!(
            apart.is_empty(),
            "{view:?}: {} pixels more than 2 levels from the whole range's, the first {:?}",
            apart.len(),
            &apart[..apart.len().min(8)]
        );
    }
}

/// `flint check` names a tile its range can't cut, with no bake: one
/// outside the range, and one with no recipe. The good tiles say nothing.
#[test]
fn check_names_a_tile_outside_its_range_and_one_with_no_recipe() {
    let dir = game("check");
    let scene = scene(true, [0.0, 900.0, 0.0])
        .replace("tile = [1, 1]", "tile = [2, 1]")
        .replace(
            "[entities.range_nw.terrain]\nspec = \"range.terrain.toml\"\n",
            "[entities.range_nw.terrain]\n",
        );
    std::fs::write(dir.join("bad.scene.toml"), scene).unwrap();
    let schemas = repo().join("schemas").to_string_lossy().into_owned();
    let out = Command::new(FLINT)
        .current_dir(&dir)
        .args(["--json", "check", "bad.scene.toml", "--schemas", &schemas])
        .output()
        .expect("run flint");
    let d: Value = serde_json::from_slice(&out.stdout).expect("one JSON document");
    let tiles: Vec<(String, String)> = d["diagnostics"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|x| x["field"] == "tile")
        .map(|x| {
            (
                x["entity"].as_str().unwrap_or("").to_string(),
                x["message"].as_str().unwrap_or("").to_string(),
            )
        })
        .collect();
    assert_eq!(tiles.len(), 2, "{d:#}");
    assert!(
        tiles
            .iter()
            .any(|(e, m)| e == "range_ne" && m.contains("outside")),
        "{tiles:?}"
    );
    assert!(
        tiles
            .iter()
            .any(|(e, m)| e == "range_nw" && m.contains("no `spec`")),
        "{tiles:?}"
    );
    assert!(!out.status.success());
}
