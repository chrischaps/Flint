//! #2354's done-when, through the player's own frame loop: a script's
//! `capture_to_sprite("thumb", #{ width: 32, height: 18 })` then
//! `draw_sprite("thumb", ..)` draws the frame it took, small, from the next
//! frame on; `#{ ui: false }` leaves the HUD out; the sprite outlasts a
//! scene change, and `forget_sprite` lets it go.
//!
//! A rendered playtest (`flint_player::playtest` with `render`): the
//! offscreen frame is copied as a window's is. The first scene's HUD is one
//! magenta rectangle over the top-left quarter, so "the HUD is in the
//! sprite" is a pixel read of the sprite drawn back. The pictures that show
//! it are #2349's `save_screenshot`. Skips without a GPU unless
//! `FLINT_REQUIRE_GPU=1`.

// A test writes its own project and reads back the pictures the player wrote
#![allow(clippy::disallowed_methods)]

use flint_player::{playtest, PlaytestOptions, PlaytestReport};
use std::path::{Path, PathBuf};

const FIRST: &str = r#"
[scene]
name = "Shutter"

[entities.shutter.script]
source = "shutter.rhai"
"#;

const SECOND: &str = r#"
[scene]
name = "Album"

[entities.album.script]
source = "album.rhai"
"#;

/// Three captures on the first frame, the HUD a magenta quarter; the next
/// scene once the first is heard.
const SHUTTER: &str = r#"
fn on_update() {
    if !persist_has("asked") {
        persist_set("asked", true);
        capture_to_sprite("thumb", #{ width: 32, height: 18 });
        capture_to_sprite("bare", #{ width: 32, height: 18, ui: false });
        capture_to_sprite("whole");
    }
}

fn on_draw_ui() {
    draw_rect(0.0, 0.0, 160.0, 90.0, 1.0, 0.0, 1.0, 1.0);
}

fn on_event(name, data) {
    if name == "sprite_captured" {
        test_log("size " + data.name, `${data.width}x${data.height}`);
        if data.name == "thumb" {
            load_scene("album.scene.toml");
        }
    } else if name == "sprite_capture_failed" {
        test_log("failed " + data.name, data.error);
    }
}
"#;

/// The next scene draws the two small sprites back at five times their
/// size, keeps a picture, forgets one and keeps another.
const ALBUM: &str = r#"
fn on_update() {
    let n = if persist_has("n") { persist_get("n") } else { 0 };
    persist_set("n", n + 1);
    if n == 3 {
        save_screenshot("kept");
    }
    if n == 8 {
        forget_sprite("thumb");
    }
    if n == 12 {
        save_screenshot("forgotten");
    }
}

fn on_draw_ui() {
    draw_sprite(0.0, 0.0, 160.0, 90.0, "thumb");
    draw_sprite(160.0, 90.0, 160.0, 90.0, "bare");
}

fn on_event(name, data) {
    if name == "screenshot_saved" {
        test_log("saved " + data.name, data.path);
    }
}
"#;

const W: u32 = 320;
const H: u32 = 180;

fn project() -> (PathBuf, PathBuf) {
    let dir = std::env::temp_dir().join(format!("flint_2354_{}", std::process::id()));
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
    std::fs::write(dir.join("scripts/album.rhai"), ALBUM).unwrap();
    std::fs::write(dir.join("album.scene.toml"), SECOND).unwrap();
    let scene = dir.join("shutter.scene.toml");
    std::fs::write(&scene, FIRST).unwrap();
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

/// Within a few levels on each channel: the sprite is the frame averaged
/// and stretched back, not its exact pixels.
fn near(a: &image::Rgba<u8>, b: &image::Rgba<u8>) -> bool {
    (0..3).all(|c| (a[c] as i32 - b[c] as i32).abs() <= 6)
}

#[test]
fn a_captured_sprite_draws_the_frame_it_took_from_the_next_frame_on() {
    let (dir, scene) = project();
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

    // Each heard, at the size asked for; with none asked, the frame's
    assert_eq!(log["size thumb"], "32x18");
    assert_eq!(log["size bare"], "32x18");
    assert_eq!(log["size whole"], format!("{W}x{H}"));
    assert!(!log.keys().any(|k| k.starts_with("failed ")), "{log:#?}");

    let pictures = dir.join("pictures");
    let kept = image::open(pictures.join("kept.png")).unwrap().to_rgba8();
    assert_eq!(kept.dimensions(), (W, H));

    // In the next scene, drawn five times its size at the top left: the
    // first scene's frame, its magenta HUD quarter in its own top left
    assert!(
        magenta(kept.get_pixel(20, 12)),
        "{:?}",
        kept.get_pixel(20, 12)
    );
    // The rest of the thumb is the first scene's sky, as the second
    // scene's own frame shows it at the top right, where nothing is drawn
    let sky = *kept.get_pixel(W - 10, 10);
    assert!(!magenta(&sky));
    let thumb_sky = kept.get_pixel(140, 75);
    assert!(near(thumb_sky, &sky), "{thumb_sky:?} against {sky:?}");

    // The capture without the HUD has no magenta anywhere
    for (x, y) in [(170, 95), (230, 130), (310, 170)] {
        let px = kept.get_pixel(x, y);
        assert!(!magenta(px), "the bare sprite at {x},{y}: {px:?}");
    }

    // Forgotten, the thumb draws nothing (no file is named thumb); the
    // bare one is still drawn
    let forgotten = image::open(pictures.join("forgotten.png"))
        .unwrap()
        .to_rgba8();
    let gone = forgotten.get_pixel(20, 12);
    assert!(!magenta(gone), "{gone:?}");
    assert!(near(gone, &sky), "{gone:?} against {sky:?}");
    assert_eq!(
        forgotten.get_pixel(230, 130),
        kept.get_pixel(230, 130),
        "the bare sprite is drawn the same before and after"
    );

    let _ = std::fs::remove_dir_all(dir);
}
