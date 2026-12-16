//! #2349's done-when, through the player's own frame loop: a script's
//! `save_screenshot("skein")` writes a window-size PNG in the run's
//! pictures folder and fires `screenshot_saved` with its path;
//! `#{ui: false}` leaves the script's HUD out; the `screenshot` action
//! (F12) saves in a scene whose script never names it.
//!
//! A rendered playtest (`flint_player::playtest` with `render`): the
//! offscreen frame is copied as a window's is, on the same async grab path.
//! The HUD is one magenta square in the top-left corner, so "the HUD is in
//! it" is a pixel read. Skips without a GPU unless `FLINT_REQUIRE_GPU=1`.

// A test writes its own project and reads back the pictures the player wrote
#![allow(clippy::disallowed_methods)]

use flint_player::{playtest, PlaytestOptions, PlaytestReport};
use std::path::{Path, PathBuf};

const SCENE: &str = r#"
[scene]
name = "Pictures"

[entities.shutter.script]
source = "shutter.rhai"

[entities.ground]
archetype = "furniture"
[entities.ground.bounds]
min = [-20, -0.1, -20]
max = [20, 0, 20]
[entities.ground.material]
color = [0.30, 0.27, 0.22, 1.0]

[entities.cube]
archetype = "furniture"
[entities.cube.transform]
position = [0, 0.5, 0]
rotation = [0, 35, 0]
[entities.cube.bounds]
min = [-0.5, -0.5, -0.5]
max = [0.5, 0.5, 0.5]
[entities.cube.material]
color = [0.72, 0.42, 0.28, 1.0]
"#;

/// Two pictures on the first frames: one with the HUD, one without; every
/// answer logged by the picture's name, so the report says what was heard.
const SHUTTER: &str = r#"
fn on_update() {
    if !persist_has("asked") {
        persist_set("asked", true);
        save_screenshot("skein");
        save_screenshot("bare", #{ ui: false });
    }
}

fn on_draw_ui() {
    draw_rect(0.0, 0.0, 64.0, 64.0, 1.0, 0.0, 1.0, 1.0);
}

fn on_event(name, data) {
    if name == "screenshot_saved" {
        test_log("saved " + data.name, data.path);
        test_log("size " + data.name, `${data.width}x${data.height}`);
    } else if name == "screenshot_failed" {
        test_log("failed " + data.name, data.error);
    }
}
"#;

/// F12 at half a second; the scene's script never mentions it.
const KEYS: &str = "0.5 tap F12\n";

const W: u32 = 320;
const H: u32 = 180;

fn project(tag: &str) -> (PathBuf, PathBuf) {
    project_with(tag, SHUTTER)
}

fn project_with(tag: &str, shutter: &str) -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("flint_2349_{tag}_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    let schemas = PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../schemas");
    let schemas = schemas.to_string_lossy().replace('\\', "/");
    std::fs::write(
        dir.join("flint.toml"),
        format!("[project]\nschemas = [\"{schemas}\"]\n"),
    )
    .unwrap();
    std::fs::write(dir.join("scripts/shutter.rhai"), shutter).unwrap();
    std::fs::write(dir.join("keys.txt"), KEYS).unwrap();
    let scene = dir.join("pictures.scene.toml");
    std::fs::write(&scene, SCENE).unwrap();
    (dir, scene)
}

/// The run, or `None` when there is no GPU to draw on.
fn played(dir: &Path, scene: &Path) -> Option<PlaytestReport> {
    let mut options = PlaytestOptions::new(scene.to_string_lossy());
    options.frame_step = 1.0 / 60.0;
    options.exit_after = Some(1.0);
    options.render = true;
    options.screen = (W as f32, H as f32);
    options.pixels_per_point = Some(1.0);
    options.input_script = Some(dir.join("keys.txt").to_string_lossy().into_owned());
    options.pictures_dir = Some(dir.join("pictures"));
    let report = playtest(&options);
    let no_gpu = report
        .failures
        .iter()
        .any(|f| f.message.contains("no GPU to draw on"));
    if no_gpu {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter for a rendered playtest");
        return None;
    }
    Some(report)
}

fn magenta(px: &image::Rgba<u8>) -> bool {
    px[0] > 240 && px[1] < 16 && px[2] > 240
}

#[test]
fn a_script_and_the_key_save_pictures_the_script_hears_of() {
    let (dir, scene) = project("shots");
    let Some(report) = played(&dir, &scene) else {
        return;
    };
    assert!(report.passed, "the run passes: {:#?}", report.failures);
    assert!(
        report.script_errors.is_empty(),
        "{:#?}",
        report.script_errors
    );
    let log = &report.log;
    eprintln!("log {log:#?}");
    let pictures = dir.join("pictures");

    // The script's two: where it was told, at the frame's size
    for name in ["skein", "bare"] {
        let path = log[&format!("saved {name}")]
            .as_str()
            .unwrap_or_else(|| panic!("{name} was heard saved: {log:#?}"));
        assert_eq!(Path::new(path), pictures.join(format!("{name}.png")));
        assert_eq!(log[&format!("size {name}")], format!("{W}x{H}"));
    }
    let skein = image::open(pictures.join("skein.png")).unwrap().to_rgba8();
    let bare = image::open(pictures.join("bare.png")).unwrap().to_rgba8();
    assert_eq!(skein.dimensions(), (W, H));
    assert_eq!(bare.dimensions(), (W, H));

    // The HUD is in one and not the other; the scene is in both
    assert!(
        magenta(skein.get_pixel(8, 8)),
        "{:?}",
        skein.get_pixel(8, 8)
    );
    assert!(!magenta(bare.get_pixel(8, 8)), "{:?}", bare.get_pixel(8, 8));
    let (x, y) = (W - 8, H - 8);
    assert_eq!(
        skein.get_pixel(x, y),
        bare.get_pixel(x, y),
        "away from the HUD the two pictures are one frame"
    );

    // F12: named for the scene (no game id) and the stepped time
    let key: Vec<_> = log
        .keys()
        .filter_map(|k| k.strip_prefix("saved pictures-t"))
        .collect();
    assert_eq!(key.len(), 1, "one picture from the key: {log:#?}");
    let key_png = pictures.join(format!("pictures-t{}.png", key[0]));
    let key_picture = image::open(&key_png).unwrap().to_rgba8();
    assert_eq!(key_picture.dimensions(), (W, H));
    assert!(
        magenta(key_picture.get_pixel(8, 8)),
        "the key keeps the HUD"
    );

    let _ = std::fs::remove_dir_all(dir);
}

/// #2353: the frame shown, and the same frame drawn twice the size (and,
/// held to 4, a scale past it), HUD in and out. Only the frame the window
/// shows when `LARGE` is false.
fn shutter_scaled(large: bool) -> String {
    let large = if large {
        r#"save_screenshot("big", #{ scale: 2 });
        save_screenshot("big_bare", #{ scale: 2, ui: false });
        save_screenshot("huge", #{ scale: 9 });"#
    } else {
        ""
    };
    SHUTTER.replace(
        r#"save_screenshot("skein");
        save_screenshot("bare", #{ ui: false });"#,
        &format!("save_screenshot(\"skein\");\n        {large}"),
    )
}

/// The mean of each channel over a block, for "the same frame, larger".
fn mean(image: &image::RgbaImage, x: u32, y: u32, side: u32) -> [f64; 3] {
    let mut sum = [0.0; 3];
    for py in y..y + side {
        for px in x..x + side {
            let p = image.get_pixel(px, py);
            for c in 0..3 {
                sum[c] += p[c] as f64;
            }
        }
    }
    sum.map(|s| s / (side * side) as f64)
}

#[test]
fn a_picture_drawn_twice_the_size_is_the_frame_with_its_hud_at_twice_the_pixels() {
    let (dir, scene) = project_with("scaled", &shutter_scaled(true));
    let Some(report) = played(&dir, &scene) else {
        return;
    };
    assert!(report.passed, "the run passes: {:#?}", report.failures);
    assert!(
        report.script_errors.is_empty(),
        "{:#?}",
        report.script_errors
    );
    let log = &report.log;
    let pictures = dir.join("pictures");

    // The event's size is the picture's; 9 is held to 4
    assert_eq!(log["size skein"], format!("{W}x{H}"), "{log:#?}");
    assert_eq!(log["size big"], format!("{}x{}", W * 2, H * 2), "{log:#?}");
    assert_eq!(log["size big_bare"], format!("{}x{}", W * 2, H * 2));
    assert_eq!(log["size huge"], format!("{}x{}", W * 4, H * 4));

    let skein = image::open(pictures.join("skein.png")).unwrap().to_rgba8();
    let big = image::open(pictures.join("big.png")).unwrap().to_rgba8();
    let big_bare = image::open(pictures.join("big_bare.png"))
        .unwrap()
        .to_rgba8();
    let huge = image::open(pictures.join("huge.png")).unwrap().to_rgba8();
    assert_eq!(big.dimensions(), (W * 2, H * 2));
    assert_eq!(huge.dimensions(), (W * 4, H * 4));

    // The 64-point square is 64 pixels in the window's frame, 128 in the
    // picture at 2 and 256 at 4: the HUD drawn at that many pixels a point
    assert!(magenta(skein.get_pixel(60, 60)));
    assert!(!magenta(skein.get_pixel(70, 70)));
    assert!(
        magenta(big.get_pixel(124, 124)),
        "{:?}",
        big.get_pixel(124, 124)
    );
    assert!(!magenta(big.get_pixel(132, 132)));
    assert!(magenta(huge.get_pixel(250, 250)));
    assert!(!magenta(huge.get_pixel(262, 262)));
    assert!(
        !magenta(big_bare.get_pixel(16, 16)),
        "ui: false leaves it out"
    );

    // The same frame: a block of the scene, away from the HUD, is the
    // same colour in both, give or take what a finer raster changes
    let (x, y, side) = (W / 2, H / 2, 32);
    let shown = mean(&skein, x, y, side);
    let larger = mean(&big, x * 2, y * 2, side * 2);
    for c in 0..3 {
        assert!(
            (shown[c] - larger[c]).abs() < 6.0,
            "the scene at 2 is the frame shown: {shown:?} against {larger:?}"
        );
    }

    // And the window's own frame is the one it draws with no picture asked
    let (plain_dir, plain_scene) = project_with("unscaled", &shutter_scaled(false));
    let plain = played(&plain_dir, &plain_scene).unwrap();
    assert!(plain.passed, "{:#?}", plain.failures);
    let alone = image::open(plain_dir.join("pictures/skein.png"))
        .unwrap()
        .to_rgba8();
    assert!(
        skein == alone,
        "drawing the larger picture leaves the window's frame as it was"
    );

    let _ = std::fs::remove_dir_all(dir);
    let _ = std::fs::remove_dir_all(plain_dir);
}

#[test]
fn a_second_run_never_writes_over_the_first() {
    let (dir, scene) = project("again");
    let Some(first) = played(&dir, &scene) else {
        return;
    };
    assert!(first.passed, "{:#?}", first.failures);
    let second = played(&dir, &scene).unwrap();
    assert!(second.passed, "{:#?}", second.failures);
    let pictures = dir.join("pictures");
    assert_eq!(
        second.log["saved skein"].as_str().map(PathBuf::from),
        Some(pictures.join("skein-2.png")),
        "{:#?}",
        second.log
    );
    assert!(pictures.join("skein.png").exists());
    let _ = std::fs::remove_dir_all(dir);
}
