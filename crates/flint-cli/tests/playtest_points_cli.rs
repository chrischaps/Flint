//! `flint playtest --pixels-per-point` and `--points-wide` (#2100): the
//! frame is `--width` x `--height` pixels and scripts see the screen in
//! points, so a HUD laid out for a 320-point screen draws half again as
//! large in a 480-pixel frame, as `flint capture`'s `points_wide` draws it.
//! An input script's pointer stays in pixels, and scripts read it in points.
//!
//! The rendered tests skip without an adapter, unless `FLINT_REQUIRE_GPU=1`.

use serde_json::Value;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A camera and a director that draws a magenta card at (20, 10) points,
/// 40 x 20, and logs the screen and the pointer as it reads them.
const SCENE: &str = "[scene]\nname = \"Points\"\n\n\
    [camera]\nposition = [0.0, 1.0, 5.0]\ntarget = [0.0, 0.5, 0.0]\nfov = 50.0\n\n\
    [entities.director]\n[entities.director.script]\nsource = \"card.rhai\"\n";

const SCRIPT: &str = "fn on_update() {\n\
    \x20   test_log(\"mouse_x\", mouse_x());\n\
    \x20   test_log(\"mouse_y\", mouse_y());\n\
    }\n\
    fn on_draw_ui() {\n\
    \x20   test_log(\"screen_width\", screen_width());\n\
    \x20   test_log(\"screen_height\", screen_height());\n\
    \x20   draw_rect(20.0, 10.0, 40.0, 20.0, 1.0, 0.0, 1.0, 1.0);\n\
    }\n";

/// The pointer to (300, 150) in the frame's pixels, then a picture.
const INPUT: &str = "0.2 mouse 300 150\n0.5 screenshot shots/card.png\n";

fn project(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("playtest_points_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    std::fs::write(dir.join("card.scene.toml"), SCENE).unwrap();
    std::fs::write(dir.join("scripts/card.rhai"), SCRIPT).unwrap();
    std::fs::write(dir.join("card.input.txt"), INPUT).unwrap();
    dir
}

fn playtest(dir: &Path, extra: &[&str]) -> (Output, Value) {
    let schemas = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../schemas")
        .to_string_lossy()
        .into_owned();
    let mut args = vec![
        "--json",
        "playtest",
        "card.scene.toml",
        "--input-script",
        "card.input.txt",
        "--schemas",
        &schemas,
        "--exit-after",
        "1",
        "--width",
        "480",
        "--height",
        "270",
    ];
    args.extend(extra);
    let out = Command::new(FLINT)
        .current_dir(dir)
        .args(&args)
        .output()
        .expect("run flint");
    let stdout = String::from_utf8_lossy(&out.stdout);
    let d: Value = serde_json::from_str(&stdout).unwrap_or_else(|e| {
        panic!(
            "stdout is one JSON document ({e}):\n{stdout}\nstderr:\n{}",
            String::from_utf8_lossy(&out.stderr)
        )
    });
    (out, d)
}

/// A rendered run, or `None` (skipped) on a machine with no GPU.
fn rendered(dir: &Path, extra: &[&str]) -> Option<Value> {
    let mut args = vec!["--render"];
    args.extend(extra);
    let (out, d) = playtest(dir, &args);
    let no_gpu = d["failures"].as_array().into_iter().flatten().any(|f| {
        f["message"]
            .as_str()
            .unwrap_or("")
            .contains("no GPU to draw on")
    });
    if no_gpu {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter for a rendered playtest");
        return None;
    }
    assert!(out.status.success(), "{d:#}");
    Some(d)
}

/// The magenta card's pixels: first and last column and row.
fn card(path: &Path) -> (u32, u32, u32, u32) {
    let img = image::open(path).unwrap().into_rgb8();
    let mut found = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in img.enumerate_pixels() {
        let [r, g, b] = p.0;
        if r > 200 && b > 200 && g < 60 {
            found.0 = found.0.min(x);
            found.1 = found.1.min(y);
            found.2 = found.2.max(x);
            found.3 = found.3.max(y);
        }
    }
    assert!(found.0 != u32::MAX, "no card in {}", path.display());
    found
}

fn logged(d: &Value, key: &str) -> f64 {
    d["log"][key]
        .as_f64()
        .unwrap_or_else(|| panic!("{key} logged: {d:#}"))
}

/// The issue's done-when: a 480 x 270 frame at 1.5 pixels a point is a
/// 320 x 180 screen to scripts, and the card they lay out in points is
/// drawn half again as large, where one pixel a point draws it at its size
#[test]
fn a_hud_laid_out_in_points_draws_at_the_runs_pixels_a_point() {
    let dir = project("scaled");
    let Some(d) = rendered(&dir, &["--pixels-per-point", "1.5"]) else {
        return;
    };
    assert_eq!(logged(&d, "screen_width"), 320.0, "{d:#}");
    assert_eq!(logged(&d, "screen_height"), 180.0);
    // The pointer went to (300, 150) pixels: (200, 100) points
    assert_eq!(logged(&d, "mouse_x"), 200.0);
    assert_eq!(logged(&d, "mouse_y"), 100.0);
    // The frame and its picture are the pixels; the report says the scale
    assert_eq!(d["render"]["width"], 480);
    assert_eq!(d["render"]["height"], 270);
    assert_eq!(d["render"]["pixels_per_point"], 1.5);
    assert_eq!(d["screenshots"][0]["width"], 480);
    let scaled = dir.join("shots/card.png");
    assert_eq!(
        card(&scaled),
        (30, 15, 89, 44),
        "60 x 30 pixels at (30, 15)"
    );

    // --points-wide says it as a shot list does: the same picture
    let wide = project("points_wide");
    let d = rendered(&wide, &["--points-wide", "320"]).unwrap();
    assert_eq!(logged(&d, "screen_width"), 320.0);
    assert!(
        std::fs::read(&scaled).unwrap() == std::fs::read(wide.join("shots/card.png")).unwrap(),
        "--points-wide 320 draws what --pixels-per-point 1.5 draws"
    );

    // One pixel a point, as before: the card at its own size, and the
    // report without the scale, so its bytes are as they were
    let plain = project("plain");
    let d = rendered(&plain, &[]).unwrap();
    assert_eq!(logged(&d, "screen_width"), 480.0);
    assert_eq!(logged(&d, "mouse_x"), 300.0);
    assert!(d["render"].get("pixels_per_point").is_none(), "{d:#}");
    assert_eq!(
        card(&plain.join("shots/card.png")),
        (20, 10, 59, 29),
        "40 x 20 pixels at (20, 10)"
    );
}

/// A run that draws nothing still tells its scripts the screen and the
/// pointer in points
#[test]
fn without_render_scripts_still_see_points() {
    let dir = project("unrendered");
    std::fs::write(dir.join("card.input.txt"), "0.2 mouse 300 150\n").unwrap();
    let (out, d) = playtest(&dir, &["--pixels-per-point", "1.5"]);
    assert!(out.status.success(), "{d:#}");
    assert_eq!(logged(&d, "screen_width"), 320.0);
    assert_eq!(logged(&d, "screen_height"), 180.0);
    assert_eq!(logged(&d, "mouse_x"), 200.0);
    assert_eq!(logged(&d, "mouse_y"), 100.0);
    assert!(d.get("render").is_none() || d["render"].is_null());
}

/// A game that says its HUD's layout once in flint.toml (#2113) is laid out
/// to it with no flag: the same points as `--points-wide 320`, and a flag
/// over it wins, an asked-for one pixel a point included
#[test]
fn the_projects_layout_is_the_runs_unless_a_flag_says_otherwise() {
    let dir = project("project_ui");
    std::fs::write(dir.join("card.input.txt"), "0.2 mouse 300 150\n").unwrap();
    std::fs::write(
        dir.join("flint.toml"),
        "[project]\nid = \"card\"\n\n[project.ui]\npoints_wide = 320\n",
    )
    .unwrap();
    let screen = |extra: &[&str]| {
        let (out, d) = playtest(&dir, extra);
        assert!(out.status.success(), "{d:#}");
        (
            logged(&d, "screen_width"),
            logged(&d, "screen_height"),
            logged(&d, "mouse_x"),
        )
    };
    assert_eq!(
        screen(&[]),
        (320.0, 180.0, 200.0),
        "flint.toml's 320 points"
    );
    assert_eq!(screen(&["--pixels-per-point", "1"]), (480.0, 270.0, 300.0));
    assert_eq!(screen(&["--points-wide", "240"]), (240.0, 135.0, 150.0));
    // Both sides: the layout fits the smaller scale, here the height's
    assert_eq!(
        screen(&["--points-wide", "240", "--points-high", "180"]),
        (320.0, 180.0, 200.0)
    );
}

/// A scale of 0 or less is refused before the run, and the two flags are
/// one choice
#[test]
fn a_bad_scale_is_refused() {
    let dir = project("refused");
    for bad in [
        &["--pixels-per-point", "0"][..],
        &["--points-wide", "-3"],
        &["--points-high", "0"],
        &["--pixels-per-point", "2", "--points-wide", "240"],
    ] {
        let mut args = vec!["playtest", "card.scene.toml"];
        args.extend(bad);
        let out = Command::new(FLINT)
            .current_dir(&dir)
            .args(&args)
            .output()
            .unwrap();
        assert!(!out.status.success(), "{bad:?} is refused");
    }
}
