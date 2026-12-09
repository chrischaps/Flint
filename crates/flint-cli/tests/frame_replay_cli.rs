//! `flint frame replay` and the window's replay (#1089, ADR 0126 decisions
//! 4 and 6), end to end: `flint render --frame-capture` writes `replay/`,
//! the frame is drawn again byte for byte, the scene pass steps a draw at a
//! time to the captured image, hiding the lantern is the scene with the
//! lantern taken out, a shadow layer, the style mask and the albedo step
//! their own draws to their captured images (#1204), a still drawn with the
//! floor grid replays with it (#1211), a model that moved is
//! named rather than crashed on, a capture with no replay inputs is
//! refused saying why, and a grass ground's and a terrain's fresh-only
//! notes come from their packages (#1882). Each test that draws skips itself without a GPU.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    repo().join("tests/fixtures/frames").join(name)
}

fn tmp(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("frame_replay_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn flint_in(dir: Option<&Path>, args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    let mut cmd = std::process::Command::new(FLINT);
    if let Some(dir) = dir {
        cmd.current_dir(dir);
    }
    for a in args {
        cmd.arg(a);
    }
    cmd.output().expect("run flint")
}

fn flint(args: &[&dyn AsRef<std::ffi::OsStr>]) -> Output {
    flint_in(None, args)
}

fn ok(o: &Output) -> String {
    assert!(
        o.status.success(),
        "stdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    String::from_utf8_lossy(&o.stdout).into_owned()
}

fn json(o: &Output) -> Value {
    let text = ok(o);
    serde_json::from_str(&text).unwrap_or_else(|e| panic!("not one JSON document ({e}):\n{text}"))
}

fn schemas() -> PathBuf {
    repo().join("schemas")
}

/// Capture `scene` at the fixtures' size into `out`; false without a GPU.
fn capture_in(dir: Option<&Path>, scene: &Path, out: &Path, schemas: &Path) -> bool {
    let o = flint_in(
        dir,
        &[
            &"render",
            &scene,
            &"--schemas",
            &schemas,
            &"--width",
            &"64",
            &"--height",
            &"36",
            &"--no-grid",
            &"--shadow-resolution",
            &"128",
            &"-o",
            &out.with_extension("png"),
            &"--frame-capture",
            &out,
        ],
    );
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return false;
    }
    ok(&o);
    true
}

fn capture(scene: &Path, out: &Path) -> bool {
    capture_in(None, scene, out, &schemas())
}

fn manifest(dir: &Path) -> Value {
    serde_json::from_str(&std::fs::read_to_string(dir.join("manifest.json")).unwrap()).unwrap()
}

fn scene_draws(m: &Value) -> Vec<String> {
    let pass = m["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Scene")
        .unwrap();
    pass["draws"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| d["entity"].as_str().unwrap_or("").to_string())
        .collect()
}

fn replay(capture: &Path, out: &Path, more: &[&str]) -> Value {
    let s = schemas();
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![
        &"--json",
        &"frame",
        &"replay",
        &capture,
        &"--schemas",
        &s,
        &"--out",
        &out,
    ];
    for m in more {
        args.push(m);
    }
    json(&flint(&args))
}

#[test]
fn a_capture_replays_byte_for_byte_and_steps_its_scene_pass_to_the_captured_image() {
    let dir = tmp("steps");
    let cap = dir.join("two.flintframe");
    if !capture(&fixture("two_crates.scene.toml"), &cap) {
        return;
    }
    // The capture holds its replay inputs, and names them: the core's three
    // (`skinning.bin` empty since #1744, rig's palettes being
    // `replay/rig/skinning.bin`; a feature's files are under its own folder,
    // the particles' since #1738)
    for f in ["world.toml", "inputs.json", "skinning.bin"] {
        assert!(cap.join("replay").join(f).is_file(), "no replay/{f}");
    }
    let m = manifest(&cap);
    assert_eq!(m["replay"]["available"], true);
    let captured = scene_draws(&m);
    assert_eq!(captured, ["crate", "ground", "lantern"]);

    // Whole: byte-identical, final image and scene pass alike
    let whole = replay(&cap, &dir.join("whole.flintframe"), &[]);
    assert_eq!(whole["identical"], true, "{whole:#}");
    assert_eq!(whole["final"]["differing"], 0);
    assert_eq!(whole["scene"]["differing"], 0);
    assert_eq!(whole["scene_draws"], 3);
    let written = manifest(&dir.join("whole.flintframe"));
    assert_eq!(written["written_by"], "flint frame replay");

    // A draw at a time: each step draws the first N, the last is the frame
    for n in 0..=3usize {
        let out = dir.join(format!("d{n}.flintframe"));
        let r = replay(&cap, &out, &["--draws", &n.to_string()]);
        assert_eq!(scene_draws(&manifest(&out)), captured[..n], "step {n}");
        assert_eq!(r["identical"], n == 3, "step {n}: {r:#}");
    }
    // The steps before the last are the scene pass being built
    let d2 = manifest(&dir.join("d2.flintframe"));
    let culled = d2["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Scene")
        .unwrap()["culled"]
        .clone();
    assert_eq!(culled[0]["entity"], "lantern");
    assert_eq!(culled[0]["culled"], "past the draw limit");

    // An entity's pixels marked: the selection outline's pass draws them
    let out = dir.join("outline.flintframe");
    let r = replay(&cap, &out, &["--outline", "crate"]);
    assert_eq!(r["controls"]["outline"], "crate");
    assert_eq!(
        r["scene"]["differing"], 0,
        "the outline drew into the scene"
    );
    assert!(r["final"]["differing"].as_u64().unwrap() > 0);
    let outline = manifest(&out)["passes"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["name"] == "Selection outline")
        .cloned()
        .unwrap();
    assert_eq!(outline["ran"], true);

    // The window steps it too: a screenshot of the replay at one draw
    let shot = dir.join("open.png");
    let o = flint(&[
        &"frame",
        &"open",
        &cap,
        &"--schemas",
        &schemas(),
        &"--draws",
        &"1",
        &"--screenshot",
        &shot,
        &"--width",
        &"1280",
        &"--height",
        &"800",
    ]);
    ok(&o);
    assert!(std::fs::metadata(&shot).unwrap().len() > 10_000);
}

/// A still `flint render` of `scene` at 160 x 90 into `out`, the grid drawn
/// unless `no_grid`; false without a GPU.
fn still_capture(scene: &Path, out: &Path, no_grid: bool) -> bool {
    let png = out.with_extension("png");
    let s = schemas();
    let mut args: Vec<&dyn AsRef<std::ffi::OsStr>> = vec![
        &"render",
        &scene,
        &"--schemas",
        &s,
        &"--width",
        &"160",
        &"--height",
        &"90",
        &"-o",
        &png,
        &"--frame-capture",
        &out,
    ];
    if no_grid {
        args.push(&"--no-grid");
    }
    let o = flint(&args);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return false;
    }
    ok(&o);
    true
}

fn renderer_inputs(cap: &Path) -> Value {
    let text = std::fs::read_to_string(cap.join("replay/inputs.json")).unwrap();
    serde_json::from_str::<Value>(&text).unwrap()["renderer"].clone()
}

#[test]
fn a_still_capture_with_the_grid_replays_byte_for_byte() {
    // #1211: a still draws the floor grid unless --no-grid, and the replay
    // always loaded with --no-grid, so stylize_props (whose YBot looked
    // like the cause) replayed 1,893 of 14,400 pixels off: the grid's
    let dir = tmp("still_grid");
    let scene = repo().join("tests/fixtures/scenes/stylize_props.scene.toml");
    let grid = dir.join("grid.flintframe");
    let bare = dir.join("bare.flintframe");
    if !still_capture(&scene, &grid, false) || !still_capture(&scene, &bare, true) {
        return;
    }
    assert_eq!(renderer_inputs(&grid)["grid"], true);
    assert_eq!(renderer_inputs(&bare)["grid"], false);
    // The grid is in the picture, so a replay without it can't pass
    assert_ne!(
        std::fs::read(grid.with_extension("png")).unwrap(),
        std::fs::read(bare.with_extension("png")).unwrap(),
        "the grid drew nothing: this test would pass on main"
    );
    for (cap, name) in [(&grid, "grid"), (&bare, "bare")] {
        let r = replay(cap, &dir.join(format!("{name}.replay.flintframe")), &[]);
        assert_eq!(r["identical"], true, "{name}: {r:#}");
        assert_eq!(r["final"]["differing"], 0, "{name}");
        assert_eq!(r["scene"]["differing"], 0, "{name}");
    }
}

#[test]
fn hiding_the_lantern_draws_the_scene_written_without_it_and_its_times_are_its_own() {
    let dir = tmp("hide");
    let two = dir.join("two.flintframe");
    let one = dir.join("one.flintframe");
    if !capture(&fixture("two_crates.scene.toml"), &two) {
        return;
    }
    assert!(capture(&fixture("one_crate.scene.toml"), &one));
    let hidden = dir.join("hidden.flintframe");
    let r = replay(&two, &hidden, &["--hide", "lantern"]);
    assert_eq!(r["identical"], false);
    assert_eq!(r["controls"]["hidden"][0], "lantern");
    let m = manifest(&hidden);
    assert_eq!(scene_draws(&m), ["crate", "ground"]);
    // Its passes carry the replay's own GPU times: what the window's bars show
    let timed = m["passes"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|p| p["gpu_ms"].is_number())
        .count();
    let adapter_times = manifest(&two)["passes"]
        .as_array()
        .unwrap()
        .iter()
        .any(|p| p["gpu_ms"].is_number());
    if adapter_times {
        assert!(timed > 0, "the replay has no GPU times");
    }

    // Pass for pass, the frame the scene without the lantern draws
    let diff = json(&flint(&[&"--json", &"frame", &"diff", &hidden, &one]));
    let images = diff["images"].as_array().unwrap();
    assert!(!images.is_empty());
    for image in images {
        assert_eq!(image["status"], "same", "{image:#}");
    }
}

/// The replay's `Overdraw` pass's images by target.
fn overdraw_images(m: &Value) -> Vec<String> {
    pass_named(m, "Overdraw")["images"]
        .as_array()
        .unwrap()
        .iter()
        .map(|i| i["target"].as_str().unwrap().to_string())
        .collect()
}

#[test]
fn each_draws_gpu_time_and_the_overdraw_are_measured_without_moving_a_pixel() {
    let dir = tmp("measure");
    let cap = dir.join("two.flintframe");
    if !capture(&fixture("two_crates.scene.toml"), &cap) {
        return;
    }
    let out = dir.join("measured.flintframe");
    let r = replay(&cap, &out, &["--draw-times", "--overdraw"]);
    // Measuring draws nothing differently: the frame and its scene pass
    // are the captured ones, byte for byte
    assert_eq!(r["identical"], true, "{r:#}");
    let m = manifest(&out);

    // Each scene draw's time, unless the adapter has no timestamps inside
    // passes (said, not failed)
    let refused = r["refused"].to_string();
    if refused.contains("TIMESTAMP_QUERY_INSIDE_PASSES") {
        eprintln!("no timestamps inside passes: draw times skipped");
    } else {
        assert_eq!(r["draw_times"]["timed"], 3, "{r:#}");
        assert_eq!(r["draw_times"]["drawn"], 3);
        assert_eq!(r["draw_times"]["frames"], 1);
        let draws = pass_named(&m, "Scene")["draws"].as_array().unwrap().clone();
        assert_eq!(draws.len(), 3);
        for d in &draws {
            let ms = d["gpu_ms"]
                .as_f64()
                .unwrap_or_else(|| panic!("untimed: {d:#}"));
            assert!((0.0..50.0).contains(&ms), "{ms} ms for {}", d["entity"]);
        }
        let costliest = r["draw_times"]["costliest"].as_array().unwrap();
        assert_eq!(costliest.len(), 3);
        let ms: Vec<f64> = costliest
            .iter()
            .map(|c| c["gpu_ms"].as_f64().unwrap())
            .collect();
        assert!(ms.windows(2).all(|w| w[0] >= w[1]), "{ms:?}");
        // `show --sort gpu` lists them costliest first, with the column
        let o = flint(&[&"frame", &"show", &out, &"--draws", &"--sort", &"gpu"]);
        let text = ok(&o);
        assert!(text.contains("GPU ms"), "{text}");
    }
    // Without the flag, no draw carries a time
    let plain = dir.join("plain.flintframe");
    replay(&cap, &plain, &[]);
    let plain_m = manifest(&plain);
    assert!(pass_named(&plain_m, "Scene")["draws"]
        .as_array()
        .unwrap()
        .iter()
        .all(|d| d.get("gpu_ms").is_none()));
    assert!(plain_m["passes"]
        .as_array()
        .unwrap()
        .iter()
        .all(|p| p["name"] != "Overdraw"));

    // The overdraw: its count and heat map, at the scene's size
    assert_eq!(overdraw_images(&m), ["overdraw_count", "overdraw"]);
    let o = &r["overdraw"];
    assert_eq!(o["pixels"], 64 * 36);
    let max = o["max"].as_u64().unwrap();
    assert!(max >= 1, "{o:#}");
    assert!(
        o["empty"].as_u64().unwrap() > 0,
        "the sky is no draw: {o:#}"
    );
    let heat = image::open(
        out.join(
            pass_named(&m, "Overdraw")["images"][1]["file"]
                .as_str()
                .unwrap(),
        ),
    )
    .unwrap();
    assert_eq!((heat.width(), heat.height()), (64, 36));

    // One opaque crate draws each of its pixels once
    let one = replay(
        &cap,
        &dir.join("one.flintframe"),
        &["--overdraw", "--draws", "1"],
    );
    assert_eq!(one["overdraw"]["max"], 1, "{:#}", one["overdraw"]);
    let shaded_one = 64 * 36 - one["overdraw"]["empty"].as_u64().unwrap();
    assert!(shaded_one > 0);
    // and every draw hidden shades nothing
    let none = replay(
        &cap,
        &dir.join("none.flintframe"),
        &[
            "--overdraw",
            "--hide",
            "crate",
            "--hide",
            "ground",
            "--hide",
            "lantern",
        ],
    );
    assert_eq!(none["overdraw"]["max"], 0, "{:#}", none["overdraw"]);
    // The whole frame shades at least what the crate alone did
    let shaded_all = 64 * 36 - o["empty"].as_u64().unwrap();
    assert!(shaded_all >= shaded_one, "{shaded_all} < {shaded_one}");
}

#[test]
fn a_render_features_draws_are_timed_counted_in_the_overdraw_and_named_by_their_pipeline() {
    // #1817: two emitters, the particles package's render feature, one
    // alpha and one additive, before a ground box
    let dir = tmp("feature_draws");
    let emitter = |name: &str, x: f32, blend: &str| {
        format!(
            "[entities.{name}.transform]\nposition = [{x}, 0.4, 0]\n\n\
             [entities.{name}.particle_emitter]\nemission_rate = 40.0\nmax_particles = 64\n\
             lifetime_min = 2.0\nlifetime_max = 2.0\nspeed_min = 0.2\nspeed_max = 0.4\n\
             direction = [0, 1, 0]\nspread = 20.0\nsize_start = 0.4\nsize_end = 0.4\n\
             color_start = [1.0, 0.6, 0.2, 0.8]\ncolor_end = [1.0, 0.6, 0.2, 0.8]\n\
             blend_mode = \"{blend}\"\n\n"
        )
    };
    let scene = format!(
        "[scene]\nname = \"Two emitters\"\n\n[camera]\nposition = [0, 1, 4]\ntarget = [0, 0.6, 0]\n\n\
         [entities.sun.light]\ntype = \"directional\"\ndirection = [0.3, 1, 0.2]\n\n\
         [entities.ground.transform]\nposition = [0, -0.05, 0]\n\n\
         [entities.ground.bounds]\nmin = [-3, -0.05, -3]\nmax = [3, 0.05, 3]\n\n{}{}",
        emitter("smoke", -0.5, "alpha"),
        emitter("flame", 0.5, "additive"),
    );
    let path = dir.join("emitters.scene.toml");
    std::fs::write(&path, scene).unwrap();
    let cap = dir.join("emitters.flintframe");
    let o = flint(&[
        &"render",
        &path,
        &"--schemas",
        &schemas(),
        &"--width",
        &"64",
        &"--height",
        &"36",
        &"--no-grid",
        &"--shadow-resolution",
        &"128",
        &"--particle-time",
        &"1",
        &"-o",
        &cap.with_extension("png"),
        &"--frame-capture",
        &cap,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);

    let out = dir.join("measured.flintframe");
    let r = replay(&cap, &out, &["--draw-times", "--overdraw"]);
    assert_eq!(r["identical"], true, "{r:#}");
    let m = manifest(&out);
    let draws = pass_named(&m, "Scene")["draws"].as_array().unwrap().clone();
    let particles: Vec<&Value> = draws.iter().filter(|d| d["kind"] == "Particles").collect();
    // Named by the pipeline each binds, with its particles as instances, as
    // the core's particle draws were before #1738
    let pipelines: Vec<&str> = particles
        .iter()
        .map(|d| d["pipeline"].as_str().unwrap())
        .collect();
    assert_eq!(
        pipelines,
        ["particles alpha", "particles additive"],
        "{draws:#?}"
    );
    for d in &particles {
        let n = d["instances"].as_u64().unwrap();
        assert!(n > 1, "a particle an instance: {d:#}");
        assert_eq!(d["triangles"].as_u64().unwrap(), n * 2, "{d:#}");
    }
    // Each one timed, as each of the core's draws is
    if r["refused"]
        .to_string()
        .contains("TIMESTAMP_QUERY_INSIDE_PASSES")
    {
        eprintln!("no timestamps inside passes: draw times skipped");
    } else {
        assert_eq!(r["draw_times"]["timed"], draws.len(), "{r:#}");
        for d in &particles {
            assert!(d["gpu_ms"].as_f64().is_some(), "untimed: {d:#}");
        }
    }
    // Counted in the overdraw: with the ground hidden, the particles alone
    // shade pixels, and they overlap (until #1817 a feature drew nothing
    // there, so this view was empty)
    let alone = replay(
        &cap,
        &dir.join("alone.flintframe"),
        &["--overdraw", "--hide", "ground"],
    );
    let o = &alone["overdraw"];
    assert!(
        o["empty"].as_u64().unwrap() < 64 * 36,
        "the particles shade: {o:#}"
    );
    assert!(o["max"].as_u64().unwrap() >= 2, "they layer: {o:#}");
}

#[test]
fn a_render_features_band_place_is_counted_in_the_overdraw() {
    // #1851: three 2D sprites stacked like cards, a layer each, so each is
    // a batch of the sprite package's band place, `Scene(Sprites(10))`.
    // Until #1665 the batches were the core's and drew in the overdraw view
    // through `sprite2d`'s twin; from #1665 to #1817 the place was skipped
    // there, and the view of a 2D scene was empty.
    let dir = tmp("band_place");
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    for (file, colour) in [
        ("sky.png", [60, 140, 230, 255]),
        ("tile.png", [230, 120, 60, 255]),
    ] {
        image::RgbaImage::from_pixel(16, 16, image::Rgba(colour))
            .save(dir.join("textures").join(file))
            .unwrap();
    }
    let card = |name: &str, x: f32, size: f32, texture: &str, layer: i32| {
        format!(
            "[entities.{name}.transform]\nposition = [{x}, 0, 0]\n\n\
             [entities.{name}.sprite]\nmode = \"sprite2d\"\ntexture = \"{texture}\"\n\
             width = {size}\nheight = {size}\nlayer = {layer}\n\n"
        )
    };
    let scene = format!(
        "[scene]\nname = \"Three cards\"\n\n[camera]\nprojection = \"orthographic\"\n\
         ortho_height = 10.0\nposition = [0, 0, 50]\ntarget = [0, 0, 0]\n\n{}{}{}",
        card("back", -1.0, 8.0, "sky.png", 0),
        card("middle", 0.0, 6.0, "tile.png", 1),
        card("front", 1.0, 4.0, "sky.png", 2),
    );
    let path = dir.join("cards.scene.toml");
    std::fs::write(&path, scene).unwrap();
    let cap = dir.join("cards.flintframe");
    if !capture_in(Some(&dir), &path, &cap, &schemas()) {
        return;
    }
    let draws = pass_named(&manifest(&cap), "Scene")["draws"]
        .as_array()
        .unwrap()
        .clone();
    let batches: Vec<&Value> = draws
        .iter()
        .filter(|d| d["kind"] == "Sprite batch")
        .collect();
    assert_eq!(batches.len(), 3, "a batch a layer: {draws:#?}");
    assert_eq!(batches.len(), draws.len(), "nothing else drawn: {draws:#?}");

    // Each batch steps the count up by one where it covers the last: the
    // back card alone is one layer, the middle on it two, the front three
    let mut shaded = Vec::new();
    for n in 1..=3 {
        let r = replay(
            &cap,
            &dir.join(format!("first_{n}.flintframe")),
            &["--overdraw", "--draws", &n.to_string()],
        );
        let o = &r["overdraw"];
        assert_eq!(o["max"], n, "{n} batches: {o:#}");
        shaded.push(64 * 36 - o["empty"].as_u64().unwrap());
    }
    // The back card is the largest, and the others lie inside it
    assert!(shaded[0] > 0, "the back card shades: {shaded:?}");
    assert_eq!(shaded[0], shaded[1], "{shaded:?}");
    assert_eq!(shaded[1], shaded[2], "{shaded:?}");

    // The whole frame: replayed byte for byte, the batches counted
    let r = replay(&cap, &dir.join("all.flintframe"), &["--overdraw"]);
    assert_eq!(r["identical"], true, "{r:#}");
    assert_eq!(r["overdraw"]["max"], 3, "{:#}", r["overdraw"]);
    assert_eq!(
        64 * 36 - r["overdraw"]["empty"].as_u64().unwrap(),
        shaded[2]
    );
}

#[test]
fn more_draws_than_one_query_set_holds_are_timed_a_batch_a_frame() {
    // 2,100 boxes in a row before the camera: past the 2,048 draws one
    // query set times, so the replay times them over two frames
    let dir = tmp("batches");
    let mut scene = String::from(
        "[scene]\nname = \"Many boxes\"\n\n[camera]\nposition = [0, 3, 12]\ntarget = [0, 0, 0]\n\n\
         [entities.sun.light]\ntype = \"directional\"\ndirection = [0.3, 1, 0.2]\n\n",
    );
    for i in 0..2100 {
        let (x, z) = ((i % 60) as f32 * 0.2 - 6.0, (i / 60) as f32 * -0.2);
        scene.push_str(&format!(
            "[entities.box_{i:04}.transform]\nposition = [{x}, 0, {z}]\n\n\
             [entities.box_{i:04}.bounds]\nmin = [-0.05, -0.05, -0.05]\nmax = [0.05, 0.05, 0.05]\n\n"
        ));
    }
    let path = dir.join("many.scene.toml");
    std::fs::write(&path, scene).unwrap();
    let cap = dir.join("many.flintframe");
    if !capture(&path, &cap) {
        return;
    }
    let drawn = scene_draws(&manifest(&cap)).len();
    assert!(drawn > 2048, "only {drawn} draws");
    let out = dir.join("timed.flintframe");
    let r = replay(&cap, &out, &["--draw-times"]);
    if r["refused"]
        .to_string()
        .contains("TIMESTAMP_QUERY_INSIDE_PASSES")
    {
        eprintln!("no timestamps inside passes: skipped");
        return;
    }
    assert_eq!(r["identical"], true, "{r:#}");
    assert_eq!(r["draw_times"]["frames"], 2, "{:#}", r["draw_times"]);
    assert_eq!(r["draw_times"]["timed"], drawn);
    assert_eq!(r["draw_times"]["drawn"], drawn);
    let m = manifest(&out);
    let draws = pass_named(&m, "Scene")["draws"].as_array().unwrap().clone();
    let untimed = draws.iter().filter(|d| !d["gpu_ms"].is_number()).count();
    assert_eq!(untimed, 0, "{untimed} of {drawn} draws untimed");
}

#[test]
fn a_capture_whose_model_moved_is_replayed_with_the_model_named() {
    let dir = tmp("moved");
    std::fs::create_dir_all(dir.join("models")).unwrap();
    std::fs::copy(
        repo().join("tests/fixtures/models/DoubleSidedCard.glb"),
        dir.join("models/card.glb"),
    )
    .unwrap();
    let scene = std::fs::read_to_string(fixture("two_crates.scene.toml"))
        .unwrap()
        .replace(
            "[entities.lantern.bounds]",
            "[entities.lantern.model]\nasset = \"card\"\n\n[entities.lantern.bounds]",
        );
    std::fs::write(dir.join("card.scene.toml"), scene).unwrap();
    let cap = dir.join("cap.flintframe");
    if !capture_in(Some(&dir), Path::new("card.scene.toml"), &cap, &schemas()) {
        return;
    }
    let assets = &manifest(&cap)["replay"]["assets"];
    assert_eq!(assets[0]["name"], "card");

    // In place: as captured, the model's split parts and all
    let o = flint_in(
        Some(&dir),
        &[
            &"--json",
            &"frame",
            &"replay",
            &cap,
            &"--schemas",
            &schemas(),
        ],
    );
    let r = json(&o);
    assert_eq!(r["identical"], true, "{r:#}");
    assert_eq!(r["assets"][0]["state"], "same");

    // Moved: named, and the frame still drawn
    std::fs::rename(dir.join("models/card.glb"), dir.join("models/card_v2.glb")).unwrap();
    let o = flint_in(
        Some(&dir),
        &[
            &"--json",
            &"frame",
            &"replay",
            &cap,
            &"--schemas",
            &schemas(),
        ],
    );
    let r = json(&o);
    assert_eq!(r["assets"][0]["state"], "missing");
    let notes = r["notes"].to_string();
    assert!(notes.contains("model card is missing"), "{notes}");
    assert_eq!(r["identical"], false);
}

/// #1737's done-when: a capture `main` made before render features had
/// sections of their own (frozen, with its `replay/`) replays after them.
/// Its inputs load with nothing said about them, the replay draws what
/// today's capture of the same scene draws, and on the adapter that made it
/// the replay is the captured frame byte for byte.
#[test]
fn a_capture_made_before_feature_sections_replays_as_it_was_drawn() {
    let dir = tmp("before_sections");
    let frozen = fixture("two_crates_before_1737.flintframe");
    // Today's capture of the scene, at the frozen one's size
    let fresh = dir.join("fresh.flintframe");
    let png = dir.join("fresh.png");
    let o = flint(&[
        &"render",
        &fixture("two_crates.scene.toml"),
        &"--schemas",
        &schemas(),
        &"--width",
        &"48",
        &"--height",
        &"27",
        &"--no-grid",
        &"--shadow-resolution",
        &"96",
        &"-o",
        &png,
        &"--frame-capture",
        &fresh,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);

    let out = dir.join("replayed.flintframe");
    let r = replay(&frozen, &out, &[]);
    let notes: Vec<&str> = r["notes"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|n| n.as_str())
        .collect();
    assert!(
        !notes
            .iter()
            .any(|n| n.contains("feature") || n.contains("inputs")),
        "the old inputs read quietly: {notes:?}"
    );
    // The replay's final image is today's render of the scene
    let surface = std::fs::read_dir(out.join("targets"))
        .unwrap()
        .map(|e| e.unwrap().path())
        .find(|p| p.to_string_lossy().ends_with("-surface.png"))
        .expect("the replay's surface image");
    assert_eq!(
        std::fs::read(&surface).unwrap(),
        std::fs::read(&png).unwrap(),
        "the frozen capture's replay draws today's frame of its scene"
    );
    // And where it was made, the frame it captured
    if manifest(&fresh)["frame"]["adapter"] == manifest(&frozen)["frame"]["adapter"] {
        assert_eq!(r["identical"], true, "{r:#}");
    }
}

#[test]
fn a_capture_without_replay_inputs_is_refused_saying_why() {
    // The frozen fixture predates replay/: its static views still read
    let o = flint(&[&"frame", &"replay", &fixture("two_crates.flintframe")]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(err.contains("holds no replay inputs"), "{err}");
    assert!(err.contains("--frame-capture"), "{err}");
}

/// The pass named `name`, a shadow layer under `Shadows` included.
fn pass_named<'a>(m: &'a Value, name: &str) -> &'a Value {
    fn find<'a>(passes: &'a Value, name: &str) -> Option<&'a Value> {
        passes.as_array()?.iter().find_map(|p| {
            if p["name"] == name {
                Some(p)
            } else {
                find(&p["passes"], name)
            }
        })
    }
    find(&m["passes"], name).unwrap_or_else(|| panic!("no {name} pass"))
}

/// A pass's draws, as `entity / mesh`.
fn draws_of(m: &Value, pass: &str) -> Vec<String> {
    pass_named(m, pass)["draws"]
        .as_array()
        .unwrap()
        .iter()
        .map(|d| format!("{} / {}", d["entity"], d["mesh"]))
        .collect()
}

#[test]
fn a_shadow_layer_steps_a_caster_at_a_time_to_the_captured_layer_and_no_other_moves() {
    let dir = tmp("shadow_steps");
    let cap = dir.join("two.flintframe");
    if !capture(&fixture("two_crates.scene.toml"), &cap) {
        return;
    }
    let casters = draws_of(&manifest(&cap), "Shadow cascade 0");
    assert_eq!(casters.len(), 3, "{casters:?}");
    for n in 0..=casters.len() {
        let out = dir.join(format!("c{n}.flintframe"));
        let r = replay(
            &cap,
            &out,
            &["--pass", "Shadow cascade 0", "--draws", &n.to_string()],
        );
        let m = manifest(&out);
        assert_eq!(draws_of(&m, "Shadow cascade 0"), casters[..n], "step {n}");
        assert_eq!(r["controls"]["pass"], "Shadow cascade 0");
        assert_eq!(r["pass_draws"], 3);
        // The layer's own image: the captured one at the last step
        assert_eq!(
            r["pass"]["differing"] == 0,
            n == casters.len(),
            "step {n}: {r:#}"
        );
        assert_eq!(r["identical"], n == casters.len(), "step {n}");
        // The scene pass draws every draw, and the other layers are whole
        assert_eq!(scene_draws(&m), scene_draws(&manifest(&cap)), "step {n}");
        let diff = json(&flint(&[&"--json", &"frame", &"diff", &cap, &out]));
        for image in diff["images"].as_array().unwrap() {
            let name = image["image"].as_str().unwrap();
            if name.starts_with("Shadow cascade 1") || name.starts_with("Shadow cascade 2") {
                assert_eq!(image["status"], "same", "step {n}: {image:#}");
            }
        }
        if n > 0 && n < casters.len() {
            let culled = &pass_named(&m, "Shadow cascade 0")["culled"];
            assert!(
                culled
                    .as_array()
                    .unwrap()
                    .iter()
                    .any(|c| c["culled"] == "past the draw limit"),
                "step {n}: {culled:#}"
            );
        }
    }

    // A pass that can't be stepped is refused, naming those that can
    let o = flint(&[
        &"frame", &"replay", &cap, &"--pass", &"Bloom", &"--draws", &"1",
    ]);
    assert!(!o.status.success());
    let err = String::from_utf8_lossy(&o.stderr);
    assert!(
        err.contains("Shadow cascade 0") && err.contains("Style mask"),
        "{err}"
    );
}

#[test]
fn the_style_mask_and_albedo_step_their_draws_to_the_captured_images() {
    let dir = tmp("style_steps");
    let cap = dir.join("props.flintframe");
    let o = flint(&[
        &"render",
        &repo().join("tests/fixtures/scenes/stylize_props.scene.toml"),
        &"--width",
        &"96",
        &"--height",
        &"54",
        // Pencil's light tone divides by the albedo, so both passes run
        &"--set",
        &"pencil.tone=light",
        &"-o",
        &dir.join("props.png"),
        &"--frame-capture",
        &cap,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);
    let m = manifest(&cap);
    for pass in ["Style mask", "Style albedo"] {
        let all = draws_of(&m, pass);
        assert!(all.len() >= 4, "{pass}: {all:?}");
        let mut last = None;
        for n in [0, all.len() / 2, all.len()] {
            let out = dir.join(format!("{}-{n}.flintframe", pass.replace(' ', "_")));
            let r = json(&flint(&[
                &"--json",
                &"frame",
                &"replay",
                &cap,
                &"--out",
                &out,
                &"--pass",
                &pass,
                &"--draws",
                &n.to_string(),
            ]));
            assert_eq!(draws_of(&manifest(&out), pass), all[..n], "{pass} step {n}");
            let differing = r["pass"]["differing"].as_u64().unwrap();
            if n == all.len() {
                assert_eq!(
                    differing, 0,
                    "{pass}: the last step isn't the captured image"
                );
            } else {
                assert!(differing > 0, "{pass} step {n} drew the whole pass");
            }
            // Each step is nearer the captured image than the one before
            if let Some(before) = last {
                assert!(
                    differing < before,
                    "{pass} step {n}: {differing} >= {before}"
                );
            }
            last = Some(differing);
        }
    }
}

/// ASCII's frozen motion bench, with the camera circling the clearing (an
/// orbit script, as the example's `ascii_orbit.rhai`), written into `dir`
/// with its models named where the fixture keeps them.
fn moving_ascii_scene(dir: &Path) -> PathBuf {
    let scenes = repo().join("tests/fixtures/scenes");
    let models = format!("{}/models/", scenes.display()).replace('\\', "/");
    let text = std::fs::read_to_string(scenes.join("ascii_motion.scene.toml"))
        .unwrap()
        .replace("./models/", &models);
    let scene = dir.join("ascii_motion.scene.toml");
    std::fs::write(
        &scene,
        format!("{text}\n[entities.orbit]\n[entities.orbit.script]\nsource = \"orbit.rhai\"\n"),
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("scripts/orbit.rhai"),
        "fn on_update() {\n    let a = 0.55 + 0.5 * total_time();\n    \
         set_camera_position(0.6 + 5.0 * a.sin(), 1.5, 4.2 + 5.0 * a.cos());\n    \
         set_camera_target(0.6, 0.6, 4.2);\n}\n",
    )
    .unwrap();
    scene
}

/// `inputs.json` of a capture, edited by `f` and written back.
fn edit_inputs(cap: &Path, f: impl FnOnce(&mut Value)) {
    let path = cap.join("replay/inputs.json");
    let mut inputs: Value = serde_json::from_str(&std::fs::read_to_string(&path).unwrap()).unwrap();
    f(&mut inputs);
    std::fs::write(&path, serde_json::to_string_pretty(&inputs).unwrap()).unwrap();
}

/// #1938: the moving ASCII bench laid out as a comic page of two panels, each
/// drawing whole-frame ASCII with a history of its own. `wide` follows the
/// orbiting frame camera; `close` looks at the clearing from a fixed place,
/// so its past differs from the wide panel's in every cell.
#[test]
fn a_panelled_ascii_frame_replays_byte_for_byte_from_each_panels_history() {
    let dir = tmp("ascii-panels-history");
    let scene = moving_ascii_scene(&dir);
    let text = std::fs::read_to_string(&scene).unwrap();
    std::fs::write(
        &scene,
        format!(
            "{text}\n[panels]\ngutter = 6\nborder = 2\n\n\
             [panels.panel.wide]\nrect = [0.0, 0.0, 0.6, 1.0]\n\n\
             [panels.panel.close]\nrect = [0.6, 0.0, 0.4, 1.0]\n\
             position = [2.4, 1.2, 6.8]\ntarget = [0.6, 0.6, 4.2]\nfov = 40.0\n"
        ),
    )
    .unwrap();
    let s = schemas();
    let examples = s.join("examples");
    let cap = dir.join("panels.flintframe");
    let o = flint(&[
        &"render",
        &scene,
        &"--schemas",
        &s,
        &"--schemas",
        &examples,
        &"--width",
        &"320",
        &"--height",
        &"180",
        &"--no-grid",
        &"--script-time",
        &"0..1",
        &"--fps",
        &"30",
        &"-o",
        &dir.join("frames/f-%05d.png"),
        &"--frame-capture",
        &cap,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);
    let m = manifest(&cap);
    let files: Vec<&str> = m["replay"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    // Each panel's history under its own name, none for the page's own view
    for view in ["wide", "close"] {
        for part in ["tone.cells", "tone.depths", "edges.cells", "edges.slots"] {
            let file = format!("replay/history/{view}/ascii.{part}.bin");
            assert!(
                files.contains(&file.as_str()),
                "{file} not listed: {files:?}"
            );
            assert!(cap.join(&file).is_file(), "no {file}");
        }
    }
    assert!(
        !files.iter().any(|f| f.starts_with("replay/history/ascii.")),
        "{files:?}"
    );
    let inputs: Value =
        serde_json::from_str(&std::fs::read_to_string(cap.join("replay/inputs.json")).unwrap())
            .unwrap();
    let mut views: Vec<&str> = inputs["renderer"]["style_history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|h| h["view"].as_str().unwrap())
        .collect();
    views.sort();
    assert_eq!(views, ["close", "wide"]);

    let replay_of = |cap: &Path, out: &str| {
        json(&flint(&[
            &"--json",
            &"frame",
            &"replay",
            &cap,
            &"--schemas",
            &s,
            &"--schemas",
            &examples,
            &"--out",
            &dir.join(out),
        ]))
    };
    let whole = replay_of(&cap, "whole.flintframe");
    assert_eq!(whole["identical"], true, "{whole:#}");
    assert_eq!(whole["final"]["differing"], 0);
    let mut said: Vec<&str> = whole["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    said.sort();
    assert_eq!(
        said,
        [
            "close: ascii: edge history taken from the capture",
            "close: ascii: tone history taken from the capture",
            "wide: ascii: edge history taken from the capture",
            "wide: ascii: tone history taken from the capture",
        ]
    );

    // The panels' pasts swapped: each panel draws from the other's, and the
    // page is off where a panel's past isn't its own
    let swapped = dir.join("swapped.flintframe");
    copy_dir(&cap, &swapped);
    edit_inputs(&swapped, |i| {
        for h in i["renderer"]["style_history"].as_array_mut().unwrap() {
            let other = if h["view"] == "wide" { "close" } else { "wide" };
            h["view"] = serde_json::json!(other);
        }
    });
    let crossed = replay_of(&swapped, "swapped-replay.flintframe");
    let off = crossed["final"]["differing"].as_u64().unwrap();
    assert!(
        off > 500,
        "only {off} pixels off with the panels' pasts swapped"
    );
}

/// A copy of the folder `from` at `to`.
fn copy_dir(from: &Path, to: &Path) {
    let _ = std::fs::remove_dir_all(to);
    for entry in walk(from) {
        let dest = to.join(entry.strip_prefix(from).unwrap());
        std::fs::create_dir_all(dest.parent().unwrap()).unwrap();
        std::fs::copy(&entry, &dest).unwrap();
    }
}

fn walk(dir: &Path) -> Vec<PathBuf> {
    let mut out = Vec::new();
    for e in std::fs::read_dir(dir).unwrap() {
        let p = e.unwrap().path();
        if p.is_dir() {
            out.extend(walk(&p));
        } else {
            out.push(p);
        }
    }
    out
}

/// #1136, the spike's measurement for #1082 repeated: a frame of moving
/// ASCII, 29/30 s into a run at 30 fps, replays byte-identical because the
/// capture holds the style's history (its tone and edge cells as the frame
/// read them). The same capture with the history taken out replays with
/// whole glyphs off, and one whose history is keyed to another grid draws
/// fresh and says why.
#[test]
fn a_moving_ascii_frame_replays_byte_for_byte_from_its_captured_history() {
    let dir = tmp("ascii-history");
    let scene = moving_ascii_scene(&dir);
    let s = schemas();
    let examples = s.join("examples");
    let cap = dir.join("ascii.flintframe");
    let o = flint(&[
        &"render",
        &scene,
        &"--schemas",
        &s,
        &"--schemas",
        &examples,
        &"--width",
        &"320",
        &"--height",
        &"180",
        &"--no-grid",
        &"--script-time",
        &"0..1",
        &"--fps",
        &"30",
        &"-o",
        &dir.join("frames/f-%05d.png"),
        &"--frame-capture",
        &cap,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);
    let m = manifest(&cap);
    let at = m["frame"]["game_time"].as_f64().unwrap();
    assert!((at - 29.0 / 30.0).abs() < 1e-6, "captured at {at}");
    // ASCII's history is captured, so it is no longer drawn fresh
    let fresh = m["replay"]["fresh_only"].as_array().unwrap();
    assert!(
        !fresh.iter().any(|f| f.as_str().unwrap().contains("ascii")),
        "{fresh:?}"
    );
    let files: Vec<&str> = m["replay"]["files"]
        .as_array()
        .unwrap()
        .iter()
        .map(|f| f.as_str().unwrap())
        .collect();
    for part in ["tone.cells", "tone.depths", "edges.cells", "edges.slots"] {
        let file = format!("replay/history/ascii.{part}.bin");
        assert!(
            files.contains(&file.as_str()),
            "{file} not listed: {files:?}"
        );
        assert!(cap.join(&file).is_file(), "no {file}");
    }

    let replay_of = |cap: &Path, out: &str| {
        json(&flint(&[
            &"--json",
            &"frame",
            &"replay",
            &cap,
            &"--schemas",
            &s,
            &"--schemas",
            &examples,
            &"--out",
            &dir.join(out),
        ]))
    };
    let whole = replay_of(&cap, "whole.flintframe");
    assert_eq!(whole["identical"], true, "{whole:#}");
    assert_eq!(whole["final"]["differing"], 0);
    assert_eq!(
        whole["history"],
        serde_json::json!([
            "ascii: edge history taken from the capture",
            "ascii: tone history taken from the capture"
        ])
    );

    // Without the history (a capture from before #1136): whole glyphs off
    let bare = dir.join("bare.flintframe");
    copy_dir(&cap, &bare);
    std::fs::remove_dir_all(bare.join("replay/history")).unwrap();
    edit_inputs(&bare, |i| {
        i["renderer"]["style_history"] = serde_json::json!([]);
    });
    let without = replay_of(&bare, "bare-replay.flintframe");
    let off = without["final"]["differing"].as_u64().unwrap();
    assert!(off > 1000, "only {off} pixels off without the history");

    // A history keyed to another grid is no past: drawn fresh, saying why
    let keyed = dir.join("keyed.flintframe");
    copy_dir(&cap, &keyed);
    edit_inputs(&keyed, |i| {
        for part in i["renderer"]["style_history"][0]["parts"]
            .as_array_mut()
            .unwrap()
        {
            part["key"]["cell"] = serde_json::json!([9.0, 9.0]);
        }
    });
    let other = replay_of(&keyed, "keyed-replay.flintframe");
    assert_eq!(other["final"]["differing"], off, "{other:#}");
    let said: Vec<&str> = other["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|n| n.as_str().unwrap())
        .collect();
    assert_eq!(said.len(), 2, "{said:?}");
    assert!(
        said.iter()
            .all(|n| n.contains("another frame's") && n.contains("cell [9.0,9.0] vs [8.0,8.0]")),
        "{said:?}"
    );
}

/// A meadow of a terrain and a grass ground, with the images it reads.
fn meadow_with_terrain(dir: &Path) -> PathBuf {
    image::GrayImage::from_fn(17, 17, |x, _| image::Luma([96 + x as u8 * 4]))
        .save(dir.join("height.png"))
        .unwrap();
    image::RgbaImage::from_pixel(17, 17, image::Rgba([255, 0, 0, 0]))
        .save(dir.join("splat.png"))
        .unwrap();
    image::RgbaImage::from_pixel(8, 8, image::Rgba([90, 120, 60, 255]))
        .save(dir.join("ground.png"))
        .unwrap();
    image::GrayImage::from_pixel(8, 8, image::Luma([255]))
        .save(dir.join("white.png"))
        .unwrap();
    let scene = dir.join("meadow.scene.toml");
    std::fs::write(
        &scene,
        r#"
[scene]
name = "Meadow and Island"

[camera]
position = [0.0, 4.0, 9.0]
target = [0.0, 0.0, 0.0]

[entities.sun.light]
type = "directional"
direction = [0.4, 0.8, 0.3]
intensity = 3.0

[entities.island.transform]
position = [-8.0, -1.0, -8.0]
[entities.island.terrain]
heightmap = "height.png"
splat_map = "splat.png"
layer0_texture = "ground.png"
layer1_texture = "ground.png"
layer2_texture = "ground.png"
layer3_texture = "ground.png"
width = 16.0
depth = 16.0
height_scale = 1.0
chunk_resolution = 16
"grass.enabled" = false

[entities.meadow.transform]
position = [-4.0, 0.5, -4.0]
[entities.meadow.grass_ground]
mask = "white.png"
width = 8.0
depth = 8.0
"grass.density" = 10.0
"grass.blade_height" = 0.4
"grass.wind_strength" = 0.0
"#,
    )
    .unwrap();
    scene
}

/// The grass and terrain packages say their own fresh-only notes (#1882):
/// a capture of a scene with both still lists each, word for word as the
/// renderer wrote them when it named the two components itself, and the
/// replay hands them on.
#[test]
fn a_capture_with_a_grass_ground_and_a_terrain_lists_both_fresh_only_notes() {
    let dir = tmp("fresh_only_packages");
    let scene = meadow_with_terrain(&dir);
    let cap = dir.join("meadow.flintframe");
    if !capture(&scene, &cap) {
        return;
    }
    let grass = "grass_ground: mask repaints since load (update_grass_mask)";
    let terrain = "terrain: runtime edits since load";
    let listed = |v: &Value| -> Vec<String> {
        v.as_array()
            .unwrap_or_else(|| panic!("no fresh_only list: {v}"))
            .iter()
            .map(|f| f.as_str().unwrap().to_string())
            .collect()
    };
    let captured = listed(&manifest(&cap)["replay"]["fresh_only"]);
    for note in [grass, terrain] {
        assert!(
            captured.iter().any(|f| f == note),
            "{note:?} not in {captured:?}"
        );
    }
    let r = replay(&cap, &dir.join("replayed.flintframe"), &[]);
    assert_eq!(listed(&r["fresh_only"]), captured, "{r:#}");
}

/// A floor in the dark and a lamp, with auto exposure adapting slowly: the
/// camera looks down at the floor, then at 0.4 s turns to the lamp, so a
/// frame at 1 s is caught part of the way down from the floor's EV to the
/// lamp's (#1920).
fn exposure_walk_scene(dir: &Path) -> PathBuf {
    let scene = dir.join("exposure_walk.scene.toml");
    std::fs::write(
        &scene,
        r#"
[scene]
name = "Exposure Walk"

[environment]
default_lights = false
shadows = false

[post_process]
auto_exposure = true
exposure_speed_brighten = 0.4
exposure_speed_darken = 0.4

[entities.floor.bounds]
min = [-20.0, -1.0, -20.0]
max = [20.0, 0.0, 20.0]
[entities.floor.material]
color = [0.03, 0.03, 0.03]
unlit = true

[entities.lamp.transform]
position = [0.0, 0.0, -30.0]
[entities.lamp.bounds]
min = [-12.0, 0.0, -1.0]
max = [12.0, 14.0, 1.0]
[entities.lamp.material]
color = [1.0, 1.0, 1.0]
emissive = [6.0, 6.0, 6.0]
unlit = true

[entities.walk.script]
source = "walk.rhai"
"#,
    )
    .unwrap();
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(
        dir.join("scripts/walk.rhai"),
        "fn on_update() {\n    set_camera_position(0.0, 3.0, 4.0);\n    \
         if total_time() < 0.4 {\n        set_camera_target(0.0, 0.0, 3.0);\n    \
         } else {\n        set_camera_target(0.0, 6.0, -30.0);\n    }\n}\n",
    )
    .unwrap();
    scene
}

/// #1920: auto exposure's state is part of a capture, so a frame caught
/// mid-adaptation replays byte for byte, stepping from where the meter was;
/// the same capture without it settles at once and draws another picture.
#[test]
fn a_capture_taken_mid_adaptation_replays_byte_for_byte_from_its_exposure() {
    let dir = tmp("exposure-replay");
    let scene = exposure_walk_scene(&dir);
    let s = schemas();
    let cap = dir.join("walk.flintframe");
    let o = flint(&[
        &"render",
        &scene,
        &"--schemas",
        &s,
        &"--width",
        &"160",
        &"--height",
        &"90",
        &"--no-grid",
        &"--script-time",
        &"0..1",
        &"--fps",
        &"30",
        &"-o",
        &dir.join("frames/f-%05d.png"),
        &"--frame-capture",
        &cap,
    ]);
    if !o.status.success() && String::from_utf8_lossy(&o.stderr).contains("headless render context")
    {
        eprintln!("no GPU adapter: skipped");
        return;
    }
    ok(&o);
    let m = manifest(&cap);
    let fresh = m["replay"]["fresh_only"].as_array().unwrap();
    assert!(
        !fresh
            .iter()
            .any(|f| f.as_str().unwrap().contains("auto exposure")),
        "{fresh:?}"
    );
    // The meter's state as the frame found it: adapting, not settled
    let exposure = renderer_inputs(&cap)["exposure"].clone();
    assert_eq!(exposure["settled"], false, "{exposure:#}");
    let ev = exposure["state"]["ev"].as_f64().unwrap();
    let target = exposure["state"]["target_ev"].as_f64().unwrap();
    assert!(
        (ev - target).abs() > 1.0,
        "caught {ev} EV heading for {target}: not mid-adaptation"
    );

    let replay_of = |cap: &Path, out: &str| {
        json(&flint(&[
            &"--json",
            &"frame",
            &"replay",
            &cap,
            &"--schemas",
            &s,
            &"--out",
            &dir.join(out),
        ]))
    };
    let whole = replay_of(&cap, "whole.flintframe");
    assert_eq!(whole["identical"], true, "{whole:#}");
    assert_eq!(whole["final"]["differing"], 0);

    // Without it (a capture from before #1920): settled at the lamp's EV
    let bare = dir.join("bare.flintframe");
    copy_dir(&cap, &bare);
    edit_inputs(&bare, |i| {
        i["renderer"].as_object_mut().unwrap().remove("exposure");
    });
    let settled = replay_of(&bare, "bare-replay.flintframe");
    let off = settled["final"]["differing"].as_u64().unwrap();
    assert!(
        off > 160 * 90 / 2,
        "only {off} pixels off without the exposure"
    );
}
