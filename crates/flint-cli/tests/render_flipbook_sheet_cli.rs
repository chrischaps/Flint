//! A flipbook clip draws from the sheet it names (#1657), end to end: a
//! sprite that wears a red sheet plays a clip cut from a blue one, and both
//! `flint render --anim-time` (a capture's animation) and `flint playtest
//! --render` (the player's frames) draw it blue. A clip that names no sheet
//! draws from the sprite's own. Before #1657 the clip's `texture` was read
//! and dropped, so all three drew red. They skip without a GPU, unless
//! `FLINT_REQUIRE_GPU=1`.

use std::path::{Path, PathBuf};
use std::process::{Command, Output};

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// A sprite that wears `walk.png` and plays `clip`, standing on the
/// frame's middle.
fn scene(clip: &str) -> String {
    format!(
        r#"[scene]
name = "Two sheets"

[camera]
projection = "orthographic"
ortho_height = 10.0
position = [0.0, 0.0, 50.0]
target = [0.0, 0.0, 0.0]

[entities.hero]
archetype = "animated_sprite"
[entities.hero.transform]
position = [0.0, 0.0, 0.0]
[entities.hero.sprite]
mode = "sprite2d"
texture = "walk.png"
width = 4.0
height = 4.0
[entities.hero.animator]
clip = "{clip}"
playing = true
"#
    )
}

/// The walk on the sprite's sheet and the attack on a sheet of its own: a
/// file the engine read before #1657 too, so the test fails there on the
/// sheet alone.
const CLIPS: &str = r#"[animation.walk]
texture = "walk.png"
frame_size = [32, 32]
frames = [
    { col = 0, row = 0, duration_ms = 100 },
    { col = 1, row = 0, duration_ms = 100 },
]

[animation.attack]
texture = "attack.png"
frame_size = [32, 32]
frames = [
    { col = 0, row = 0, duration_ms = 100 },
    { col = 1, row = 0, duration_ms = 100 },
]
"#;

/// A wave that names no sheet, in a file of its own (before #1657 a clip
/// without `texture` was refused, and its whole file with it).
const BARE_CLIPS: &str = r#"[animation.wave]
frame_size = [32, 32]
frames = [
    { col = 0, row = 0, duration_ms = 100 },
    { col = 1, row = 0, duration_ms = 100 },
]
"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A project with both sheets and the clips, its scene playing `clip`.
fn project(name: &str, clip: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_flipbook_sheet_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("textures")).unwrap();
    std::fs::create_dir_all(dir.join("animations")).unwrap();
    for (file, colour) in [
        ("walk.png", [220, 40, 40, 255]),
        ("attack.png", [40, 60, 230, 255]),
    ] {
        image::RgbaImage::from_pixel(64, 32, image::Rgba(colour))
            .save(dir.join("textures").join(file))
            .unwrap();
    }
    std::fs::write(dir.join("animations/hero.sprite.toml"), CLIPS).unwrap();
    std::fs::write(dir.join("animations/bare.sprite.toml"), BARE_CLIPS).unwrap();
    std::fs::write(dir.join("hero.scene.toml"), scene(clip)).unwrap();
    dir
}

fn run(dir: &Path, args: &[&str]) -> Output {
    Command::new(FLINT)
        .current_dir(dir)
        .args(args)
        .output()
        .expect("run flint")
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn schemas() -> String {
    repo().join("schemas").to_string_lossy().into_owned()
}

/// `flint render --anim-time`, or `None` (skipped) with no GPU.
fn render(dir: &Path) -> Option<PathBuf> {
    let schemas = schemas();
    let (w, h) = (WIDTH.to_string(), HEIGHT.to_string());
    let args = [
        "render",
        "hero.scene.toml",
        "--schemas",
        &schemas,
        "--width",
        &w,
        "--height",
        &h,
        "--no-grid",
        "--anim-time",
        "0.05",
        "-o",
        "out.png",
    ];
    let out = run(dir, &args);
    if !out.status.success() && stderr(&out).contains("headless render context") {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter for a render");
        return None;
    }
    assert!(
        out.status.success(),
        "flint render failed: {}",
        stderr(&out)
    );
    Some(dir.join("out.png"))
}

/// How many pixels of the frame show each sheet: (red, blue). The clear
/// colour is neither.
fn sheets_seen(png: &Path) -> (usize, usize) {
    let img = image::open(png).unwrap().to_rgb8();
    let red = img
        .pixels()
        .filter(|p| p.0[0] as i32 > p.0[2] as i32 + 60)
        .count();
    let blue = img
        .pixels()
        .filter(|p| p.0[2] as i32 > p.0[0] as i32 + 60)
        .count();
    (red, blue)
}

/// The sprite is 4 of the camera's 10 units tall: some thousands of pixels
/// at 320x180, all of one sheet.
const SPRITE_AT_LEAST: usize = 1000;

#[test]
fn a_clip_on_its_own_sheet_draws_from_it_in_a_render() {
    let dir = project("render_attack", "attack");
    let Some(png) = render(&dir) else { return };
    let (red, blue) = sheets_seen(&png);
    assert!(
        blue > SPRITE_AT_LEAST && red == 0,
        "the attack's sheet is blue: {blue} blue pixels, {red} red"
    );
}

#[test]
fn a_clip_that_names_no_sheet_draws_from_the_sprites_own() {
    let dir = project("render_wave", "wave");
    let Some(png) = render(&dir) else { return };
    let (red, blue) = sheets_seen(&png);
    assert!(
        red > SPRITE_AT_LEAST && blue == 0,
        "the sprite's own sheet is red: {red} red pixels, {blue} blue"
    );
}

#[test]
fn a_clip_on_its_own_sheet_draws_from_it_in_the_players_frames() {
    let dir = project("playtest_attack", "attack");
    let schemas = schemas();
    let (w, h) = (WIDTH.to_string(), HEIGHT.to_string());
    let args = [
        "--json",
        "playtest",
        "hero.scene.toml",
        "--schemas",
        &schemas,
        "--render",
        "--width",
        &w,
        "--height",
        &h,
        "--screenshot",
        "shot.png",
        "--screenshot-at",
        "0.25",
        "--exit-after",
        "0.5",
    ];
    let out = run(&dir, &args);
    let stdout = String::from_utf8_lossy(&out.stdout);
    if stdout.contains("no GPU to draw on") {
        flint_render::gpu_select::skip_without_gpu("no GPU adapter for a rendered playtest");
        return;
    }
    assert!(
        out.status.success(),
        "flint playtest failed:\n{stdout}\n{}",
        stderr(&out)
    );
    let (red, blue) = sheets_seen(&dir.join("shot.png"));
    assert!(
        blue > SPRITE_AT_LEAST && red == 0,
        "the attack's sheet is blue: the player drew {blue} blue pixels, {red} red"
    );
}
