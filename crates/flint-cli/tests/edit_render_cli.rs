//! `flint edit <file> --render out.png` for every kind of file (#712): each
//! editor's still goes through the one editor host, so each kind writes a
//! picture of the size asked for, and a flag the kind doesn't take fails
//! before anything opens. They skip themselves on a machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A texture generator's spec, small so the test is quick
const TEXTURE: &str = r##"generator = "texture_v1"

[meta]
name = "test_plaster"
description = "A small plaster for the test"
version = "1.0.0"
tags = ["texture"]

[seed]
mode = "fixed"
value = 7

[params]
pattern = "perlin_organic"
width = 64
height = 64
output_maps = ["albedo", "normal", "roughness"]
base_color = "#C8B89A"
"##;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("edit_render_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn edit(file: &Path, out: &Path, args: &[&str]) -> Output {
    std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("edit")
        .arg(file)
        .args(["--width", "160", "--height", "96", "--render"])
        .arg(out)
        .args(args)
        .output()
        .expect("run flint")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// Whether this run had no GPU to draw with, which isn't this test's business.
fn no_gpu(o: &Output) -> bool {
    if !o.status.success() && stderr(o).contains("headless render context") {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter");
        return true;
    }
    false
}

/// The still's size and the widest spread (standard deviation, 0..1) of
/// its red, green and blue: a frame of one colour has none.
fn picture(path: &Path) -> ((u32, u32), f64) {
    let img = image::open(path).unwrap().to_rgb8();
    let n = (img.width() * img.height()) as f64;
    let spread = (0..3)
        .map(|c| {
            let mean = img.pixels().map(|p| p[c] as f64).sum::<f64>() / n;
            let var = img
                .pixels()
                .map(|p| (p[c] as f64 - mean).powi(2))
                .sum::<f64>()
                / n;
            var.sqrt() / 255.0
        })
        .fold(0.0, f64::max);
    (img.dimensions(), spread)
}

/// #712's done-when: a still of every kind, including the three that had
/// none (a procgen mesh, a texture, a terrain), at the size asked for and
/// not one flat colour.
#[test]
fn every_kind_of_file_renders_a_still() {
    let tmp = dir("every_kind");
    std::fs::write(tmp.join("plaster.procgen.toml"), TEXTURE).unwrap();
    let kinds: [(&str, PathBuf, &[&str]); 8] = [
        (
            "scene",
            repo().join("tests/fixtures/scenes/stylize_props.scene.toml"),
            &["--no-grid"],
        ),
        (
            "model",
            repo().join("tests/fixtures/scenes/models/barrel.glb"),
            &["--yaw", "30"],
        ),
        (
            "particles",
            repo().join("packages/particles/goldens/scenes/particles/campfire.particles.toml"),
            &["--anim-time", "0.5"],
        ),
        (
            "mesh",
            repo().join("tests/fixtures/scenes/woozy_grove/specs/grove_oak.procgen.toml"),
            &["--seed", "3"],
        ),
        ("texture", tmp.join("plaster.procgen.toml"), &[]),
        (
            "graph",
            repo().join("tests/fixtures/scenes/editors/specs/tavern_plank.procgen.toml"),
            &[],
        ),
        // A missing terrain spec is made from the default one, as the
        // window makes it
        ("terrain", tmp.join("new.terrain.toml"), &["--pitch", "40"]),
        (
            "track",
            repo().join("tests/fixtures/scenes/editors/sweep_garden.scene.toml"),
            &["--spline"],
        ),
    ];
    for (kind, file, args) in kinds {
        let out = tmp.join(format!("{kind}.png"));
        let o = edit(&file, &out, args);
        if no_gpu(&o) {
            return;
        }
        assert!(o.status.success(), "{kind}: {}", stderr(&o));
        let (size, spread) = picture(&out);
        assert_eq!(size, (160, 96), "{kind}: the size asked for");
        assert!(spread > 0.01, "{kind}: one flat colour (spread {spread})");
    }
}

/// `flint edit <scene>` says its load in one line, the player's (#1164):
/// the entities, each kind of file, the time and the warnings, and no
/// `Loaded scene:` / `Entities:` pair or per-file list. The scene viewer
/// and the track editor alike; `--log-format json` makes it one object
/// with the figures as fields.
#[test]
fn a_scene_says_one_load_summary_as_the_player_does() {
    let tmp = dir("summary");
    for (kind, scene, args) in [
        (
            "scene",
            "tests/fixtures/scenes/stylize_props.scene.toml",
            &[][..],
        ),
        (
            "track",
            "tests/fixtures/scenes/editors/sweep_garden.scene.toml",
            &["--spline"][..],
        ),
    ] {
        let o = edit(&repo().join(scene), &tmp.join(format!("{kind}.png")), args);
        if no_gpu(&o) {
            return;
        }
        assert!(o.status.success(), "{kind}: {}", stderr(&o));
        let text = stderr(&o);
        let loads: Vec<&str> = text.lines().filter(|l| l.contains("Loaded ")).collect();
        let summary: Vec<&&str> = loads
            .iter()
            .filter(|l| l.contains(" entities, ") && l.contains(" ms; "))
            .collect();
        assert_eq!(summary.len(), 1, "{kind}: one summary line\n{text}");
        assert!(
            summary[0].contains("stylize_props") || summary[0].contains("sweep_garden"),
            "{kind}: the summary names the scene: {}",
            summary[0]
        );
        assert!(
            !text.contains("Loaded scene:") && !text.contains("Entities:"),
            "{kind}: the old pair is gone\n{text}"
        );
        assert!(
            !text.contains("Loaded model:"),
            "{kind}: files are counted, not listed\n{text}"
        );

        let mut json_args = args.to_vec();
        json_args.extend(["--log-format", "json"]);
        let o = edit(
            &repo().join(scene),
            &tmp.join(format!("{kind}-json.png")),
            &json_args,
        );
        assert!(o.status.success(), "{kind} json: {}", stderr(&o));
        let summaries: Vec<serde_json::Value> = stderr(&o)
            .lines()
            .map(|l| {
                serde_json::from_str::<serde_json::Value>(l)
                    .unwrap_or_else(|e| panic!("{kind}: not a JSON line ({e}): {l}"))
            })
            .filter(|v| v["target"] == "load" && v.get("entities").is_some())
            .collect();
        assert_eq!(summaries.len(), 1, "{kind}: {}", stderr(&o));
        let s = &summaries[0];
        assert!(s["entities"].as_u64().unwrap() > 0, "{s}");
        assert!(s["ms"].is_u64() && s["warnings"].is_u64(), "{s}");
    }
}

/// #1154: the track editor's still shows what the track editor is for, the
/// spline and its control points, painted over the scene by the same
/// overlay the window paints (`Editor::overlay`). Its curve is the one
/// green (80, 200, 120) in the picture and its points are white discs, so
/// the still is held to pixels of both; before #1154 it had none of either.
#[test]
fn the_track_still_shows_the_spline_and_its_points() {
    let tmp = dir("track");
    let out = tmp.join("track.png");
    let scene = repo().join("tests/fixtures/scenes/editors/sweep_garden.scene.toml");
    let o = std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("edit")
        .arg(&scene)
        .args(["--spline", "--width", "960", "--height", "540", "--render"])
        .arg(&out)
        .output()
        .expect("run flint");
    if no_gpu(&o) {
        return;
    }
    assert!(o.status.success(), "{}", stderr(&o));
    let img = image::open(&out).unwrap().to_rgb8();
    let near = |p: &image::Rgb<u8>, c: [u8; 3], within: i32| {
        (0..3).all(|i| (p[i] as i32 - c[i] as i32).abs() <= within)
    };
    let curve = img.pixels().filter(|p| near(p, [80, 200, 120], 6)).count();
    let points = img.pixels().filter(|p| near(p, [255, 255, 255], 2)).count();
    // The loop is a few hundred pixels round in a 960-pixel still, much of it
    // under its eight points, each a white disc of radius 6 (about 110 pixels)
    assert!(curve > 150, "the curve drew {curve} pixels");
    assert!(
        points > 400,
        "the control points drew {points} white pixels"
    );
}

/// #1441: `flint edit <scene> --render` sweeps the scene's `spline_mesh`es
/// as `flint render` does, so a still of the Sweep Garden from the scene
/// viewer is `flint render`'s of it byte for byte, all six shapes there.
/// Before, the viewer drew the lawn alone.
#[test]
fn the_scene_viewer_draws_what_flint_render_draws_of_a_swept_track() {
    let tmp = dir("swept");
    let scene = repo().join("tests/fixtures/scenes/editors/sweep_garden.scene.toml");
    let viewer = tmp.join("viewer.png");
    let o = edit(&scene, &viewer, &["--no-grid"]);
    if no_gpu(&o) {
        return;
    }
    assert!(o.status.success(), "{}", stderr(&o));
    let render = tmp.join("render.png");
    let o = std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("render")
        .arg(&scene)
        .args(["--width", "160", "--height", "96", "--no-grid", "-o"])
        .arg(&render)
        .output()
        .expect("run flint");
    assert!(o.status.success(), "{}", stderr(&o));
    assert!(
        std::fs::read(&viewer).unwrap() == std::fs::read(&render).unwrap(),
        "the viewer's still and flint render's differ"
    );
}

/// #1855's done-when: the terrain editor's still of a recipe whose layers
/// have surfaces (a normal map, a roughness of their own, triplanar) is
/// `flint render`'s of a scene naming the recipe, byte for byte, from one
/// camera. The editor draws the heights quantized as the scene's are.
#[test]
fn the_terrain_editor_draws_a_recipes_layer_surfaces_as_a_scene_does() {
    let tmp = dir("terrain_surfaces");
    let snow = repo().join("tests/fixtures/scenes/terrain/snow");
    let camera = [
        "--no-grid",
        "--distance",
        "110",
        "--pitch",
        "25",
        "--yaw",
        "200",
        "--target",
        "60,15,60",
    ];
    let editor = tmp.join("editor.png");
    let o = edit(&snow.join("snow.terrain.toml"), &editor, &camera);
    if no_gpu(&o) {
        return;
    }
    assert!(o.status.success(), "{}", stderr(&o));
    let render = tmp.join("render.png");
    let o = std::process::Command::new(FLINT)
        .current_dir(repo())
        .arg("render")
        .arg(snow.join("snow_recipe.scene.toml"))
        .args(["--width", "160", "--height", "96", "-o"])
        .arg(&render)
        .args(camera)
        .output()
        .expect("run flint");
    assert!(o.status.success(), "{}", stderr(&o));
    let (a, b) = (
        image::open(&editor).unwrap().to_rgba8(),
        image::open(&render).unwrap().to_rgba8(),
    );
    let differ = a.pixels().zip(b.pixels()).filter(|(p, q)| p != q).count();
    assert_eq!(
        differ, 0,
        "pixels where the editor's still and flint render's differ"
    );
}

/// #2277: `--show-scatter` paints where each scatter rule grows over the
/// terrain editor's still, a dot a tree in its rule's colour (the stand's
/// one rule is ember, ringed darker), with the legend. Without it the
/// still has no ember at all, and on a recipe with no scatter rule the flag
/// paints nothing, so the still is the bare view byte for byte: the
/// overlay off is every terrain still as it was.
#[test]
fn the_terrain_still_shows_where_each_scatter_rule_grows() {
    let tmp = dir("terrain_scatter");
    let stand = repo().join("tests/fixtures/scenes/terrain/stand.terrain.toml");
    let camera = ["--no-grid", "--pitch", "60", "--distance", "200"];
    let ember = |path: &Path| {
        let img = image::open(path).unwrap().to_rgb8();
        img.pixels()
            .filter(|p| {
                let [r, g, b] = [p[0] as i32, p[1] as i32, p[2] as i32];
                (r - 240).abs() <= 8 && (g - 138).abs() <= 8 && (b - 52).abs() <= 8
            })
            .count()
    };
    let shown = tmp.join("shown.png");
    let o = edit(&stand, &shown, &[&camera[..], &["--show-scatter"]].concat());
    if no_gpu(&o) {
        return;
    }
    assert!(o.status.success(), "{}", stderr(&o));
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(said.contains("scatter: pines 221"), "{said}");
    // 221 pines, most of them seen, each a few pixels at 160 x 96
    let dots = ember(&shown);
    assert!(dots > 150, "the dots drew {dots} ember pixels");

    let hidden = tmp.join("hidden.png");
    let o = edit(&stand, &hidden, &camera);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(ember(&hidden), 0, "ember with the overlay off");

    let snow = repo().join("tests/fixtures/scenes/terrain/snow/snow.terrain.toml");
    let (bare, flagged) = (tmp.join("bare.png"), tmp.join("flagged.png"));
    assert!(edit(&snow, &bare, &camera).status.success());
    assert!(edit(
        &snow,
        &flagged,
        &[&camera[..], &["--show-scatter"]].concat()
    )
    .status
    .success());
    assert!(
        std::fs::read(&bare).unwrap() == std::fs::read(&flagged).unwrap(),
        "a recipe with no scatter rule drew something over its still"
    );
}

/// #2267: `--line` draws a line falloff's points over the terrain still,
/// in the cold blue of a line that carves (the gully), and says which; a
/// still without it draws none of that blue; a layer that is no line is
/// refused, naming the recipe's lines.
#[test]
fn the_terrain_still_draws_a_lines_points_over_the_ground() {
    let tmp = dir("terrain_line");
    let recipe = repo().join("tests/fixtures/scenes/terrain/lines.terrain.toml");
    let camera = ["--no-grid", "--pitch", "70", "--distance", "800"];
    // The carving line's tint (112, 196, 255), wherever it is opaque
    let ice = |path: &Path| {
        let img = image::open(path).unwrap().to_rgb8();
        img.pixels()
            .filter(|p| {
                let [r, g, b] = [p[0] as i32, p[1] as i32, p[2] as i32];
                (r - 112).abs() <= 12 && (g - 196).abs() <= 12 && (b - 255).abs() <= 12
            })
            .count()
    };
    let shown = tmp.join("shown.png");
    let o = edit(&recipe, &shown, &[&camera[..], &["--line", "5"]].concat());
    if no_gpu(&o) {
        return;
    }
    assert!(o.status.success(), "{}", stderr(&o));
    let said = String::from_utf8_lossy(&o.stdout);
    assert!(said.contains("line: height_layers[5], 4 points"), "{said}");
    let lit = ice(&shown);
    // Its points and rings at 160 x 96: a dozen or so pixels
    assert!(
        lit > 8,
        "the gully's points and rings drew {lit} blue pixels"
    );

    let bare = tmp.join("bare.png");
    let o = edit(&recipe, &bare, &camera);
    assert!(o.status.success(), "{}", stderr(&o));
    assert_eq!(ice(&bare), 0, "blue with no line drawn");

    let o = edit(
        &recipe,
        &tmp.join("no.png"),
        &[&camera[..], &["--line", "0"]].concat(),
    );
    assert!(!o.status.success());
    let err = stderr(&o);
    assert!(
        err.contains("Gradient") && err.contains("its lines: 2, 5, 6"),
        "{err}"
    );
}

/// The camera flags mean the same in every editor with a view: a yaw
/// turns the procgen mesh as it turns the model.
#[test]
fn a_camera_flag_moves_every_editors_view() {
    let tmp = dir("camera");
    for (kind, file) in [
        (
            "mesh",
            repo().join("tests/fixtures/scenes/woozy_grove/specs/grove_oak.procgen.toml"),
        ),
        (
            "model",
            repo().join("tests/fixtures/scenes/models/barrel.glb"),
        ),
        ("terrain", tmp.join("t.terrain.toml")),
    ] {
        let a = tmp.join(format!("{kind}-a.png"));
        let b = tmp.join(format!("{kind}-b.png"));
        let o = edit(&file, &a, &[]);
        if no_gpu(&o) {
            return;
        }
        assert!(o.status.success(), "{kind}: {}", stderr(&o));
        let o = edit(&file, &b, &["--yaw", "120", "--distance", "5"]);
        assert!(o.status.success(), "{kind}: {}", stderr(&o));
        assert_ne!(
            std::fs::read(&a).unwrap(),
            std::fs::read(&b).unwrap(),
            "{kind}: --yaw / --distance changed nothing"
        );
    }
}

/// A flag the kind doesn't take is an error naming what it applies to,
/// before any window or GPU (it used to be ignored).
#[test]
fn a_flag_the_editor_doesnt_take_is_an_error() {
    let tmp = dir("flags");
    std::fs::write(tmp.join("plaster.procgen.toml"), TEXTURE).unwrap();
    for (file, args, says) in [
        (
            tmp.join("plaster.procgen.toml"),
            vec!["--yaw", "30"],
            "--yaw doesn't apply to a procgen texture spec",
        ),
        (
            repo().join("tests/fixtures/scenes/models/barrel.glb"),
            vec!["--seed", "4"],
            "--seed doesn't apply to a model",
        ),
        (
            repo().join("tests/fixtures/scenes/editors/specs/tavern_plank.procgen.toml"),
            vec!["--no-grid"],
            "--no-grid doesn't apply to a texture pipeline spec",
        ),
        (
            repo().join("packages/particles/goldens/scenes/particles/campfire.particles.toml"),
            vec!["--clip", "Walk"],
            "--clip doesn't apply to a particle effect",
        ),
        (
            repo().join("tests/fixtures/scenes/models/barrel.glb"),
            vec!["--show-scatter"],
            "--show-scatter doesn't apply to a model",
        ),
    ] {
        let o = edit(&file, &tmp.join("x.png"), &args);
        assert!(!o.status.success(), "{args:?} passed");
        assert!(stderr(&o).contains(says), "{args:?}: {}", stderr(&o));
        assert!(!tmp.join("x.png").exists(), "{args:?} rendered anyway");
    }
}
