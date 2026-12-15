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
    std::fs::write(dir.join("scripts/shutter.rhai"), SHUTTER).unwrap();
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
