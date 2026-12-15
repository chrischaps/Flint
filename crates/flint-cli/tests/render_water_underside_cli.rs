//! The water's surface seen from below (#2319), end to end through `flint
//! render`: with a `water_underside`, an eye a metre and a half under
//! `[environment] water_surface`, looking straight up, sees the sky through
//! a bright window overhead and the water mirrored past its rim, both moving
//! with `--time`; from above the surface, or with no `water_underside`,
//! nothing of it draws. The component is the ocean package's, so a flint
//! without it says so and passes. They skip themselves on a machine
//! without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A sun nearly overhead, a sky to mirror, and no effects. The camera is
/// the test's.
const STAGE: &str = r#"
[scene]
name = "Under the surface"

[environment]
ambient_sky = [0.02, 0.05, 0.07]
ambient_ground = [0.01, 0.02, 0.025]

[post_process]
bloom_enabled = false
ssao_enabled = false

[entities.water]
[entities.water.sky]
zenith_color = [0.05, 0.22, 0.28, 1.0]
horizon_color = [0.01, 0.06, 0.08, 1.0]
haze_color = [0.01, 0.06, 0.08, 1.0]
cloud_coverage = 0.0
sun_glow = 0.0

[entities.sun]
[entities.sun.light]
type = "directional"
direction = [0.1, 1.0, 0.05]
color = [1.0, 0.97, 0.9]
intensity = 4.0

[entities.floor]
[entities.floor.bounds]
min = [-40, -0.2, -40]
max = [40, 0, 40]
[entities.floor.material]
color = [0.7, 0.64, 0.52, 1.0]
roughness = 0.95
"#;

/// The surface ten metres up, rippled, and the camera a metre and a half
/// under it looking up: the window (about 1.7 m across the surface's
/// radius from here) fills the middle, and the 90 degree view reaches past
/// its rim at the sides.
const WET: &str = r#"
water_absorption = [0.21, 0.055, 0.032]
water_surface = 10.0
caustics = 0.9
caustics_scale = 2.2

[camera]
position = [0.0, 8.5, 0.0]
target = [0.0, 20.0, 0.01]
fov = 90.0
"#;

/// The surface drawn from below.
const UNDERSIDE: &str = "\n[entities.surface]\n[entities.surface.water_underside]\n";

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_water_underside_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

/// `extra` goes under `[environment]` until its own first table.
fn render(dir: &Path, name: &str, extra: &str, time: &str) -> (Output, PathBuf) {
    let scene = STAGE.replace(
        "ambient_ground = [0.01, 0.02, 0.025]\n",
        &format!("ambient_ground = [0.01, 0.02, 0.025]\n{extra}\n"),
    );
    let path = dir.join(format!("{name}.scene.toml"));
    std::fs::write(&path, scene).unwrap();
    let out = dir.join(format!("{name}.png"));
    let run = std::process::Command::new(FLINT)
        .arg("render")
        .arg(&path)
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .args(["--width", &WIDTH.to_string()])
        .args(["--height", &HEIGHT.to_string()])
        .args(["--time", time])
        .arg("--no-grid")
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    (run, out)
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && stderr(o).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

/// Whether this flint has the ocean package, which draws the underside.
fn has_ocean() -> bool {
    let out = std::process::Command::new(FLINT)
        .args(["--json", "package", "list", "--built"])
        .output()
        .expect("run flint");
    let doc: serde_json::Value = serde_json::from_slice(&out.stdout).unwrap_or_default();
    let has = doc["packages"]
        .as_array()
        .is_some_and(|ps| ps.iter().any(|p| p["name"] == "ocean"));
    if !has {
        eprintln!("this flint has no ocean package: skipped");
    }
    has
}

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", stderr(o));
}

fn luma(png: &Path) -> image::GrayImage {
    image::open(png).unwrap().to_luma8()
}

/// The mean luma of the columns `from..to`, every row.
fn mean_columns(img: &image::GrayImage, from: u32, to: u32) -> f32 {
    let mut sum = 0u64;
    for y in 0..img.height() {
        for x in from..to {
            sum += img.get_pixel(x, y).0[0] as u64;
        }
    }
    sum as f32 / ((to - from) * img.height()) as f32
}

#[test]
fn from_below_the_sky_shows_through_a_window_and_the_water_is_mirrored_past_it() {
    if !has_ocean() {
        return;
    }
    let dir = dir("window");
    let under = format!("{WET}{UNDERSIDE}");
    let (run, still) = render(&dir, "still", &under, "0");
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let img = luma(&still);
    // The window: the middle, inside the critical angle, is the sky's
    // light come down through the surface
    let middle = mean_columns(&img, WIDTH / 2 - 20, WIDTH / 2 + 20);
    // Past its rim, at the sides, the surface is a mirror of the dark
    // water below
    let sides = (mean_columns(&img, 0, 20) + mean_columns(&img, WIDTH - 20, WIDTH)) / 2.0;
    assert!(
        middle > 2.0 * sides && middle > 60.0,
        "the window ({middle:.1}) is bright beside the mirror past it ({sides:.1})"
    );

    // The ripples are the caustics', on the frame's clock: the window's
    // rim moves
    let (run, later) = render(&dir, "later", &under, "1");
    ok(&run);
    let (a, b) = (luma(&still), luma(&later));
    let moved = a
        .pixels()
        .zip(b.pixels())
        .filter(|(p, q)| (p.0[0] as i32 - q.0[0] as i32).abs() > 8)
        .count();
    assert!(
        moved > (WIDTH * HEIGHT / 50) as usize,
        "a second later {moved} pixels moved"
    );

    // A calm surface (no caustics) is a flat mirror round a still,
    // round window: nothing moves
    let calm = under.replace("caustics = 0.9", "caustics = 0.0");
    let (run, calm_a) = render(&dir, "calm_a", &calm, "0");
    ok(&run);
    let (run, calm_b) = render(&dir, "calm_b", &calm, "0.5");
    ok(&run);
    assert_eq!(
        std::fs::read(&calm_a).unwrap(),
        std::fs::read(&calm_b).unwrap(),
        "a calm surface is the same at every time"
    );
}

#[test]
fn from_above_the_surface_nothing_of_it_draws() {
    let dir = dir("above");
    // Looking down at the floor from over the surface, which lies under
    // it: no water anywhere the frame reaches
    let camera = "\n[camera]\nposition = [0.0, 6.0, 12.0]\ntarget = [0.0, 0.0, 0.0]\n";
    let (run, dry) = render(&dir, "dry", camera, "0");
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, wet) = render(
        &dir,
        "wet",
        &format!("water_surface = -5.0{camera}{UNDERSIDE}"),
        "0",
    );
    ok(&run);
    assert_eq!(
        std::fs::read(&dry).unwrap(),
        std::fs::read(&wet).unwrap(),
        "a surface under the eye draws nothing over the dry frame"
    );
}

#[test]
fn without_a_water_underside_nothing_draws_from_below() {
    if !has_ocean() {
        return;
    }
    // The same water and eye with and without the component: the surface
    // is the component's to draw, and a scene that only lights its water
    // (#2313) keeps the frame it had
    let dir = dir("unasked");
    let (run, plain) = render(&dir, "plain", WET, "0");
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, drawn) = render(&dir, "drawn", &format!("{WET}{UNDERSIDE}"), "0");
    ok(&run);
    let (a, b) = (luma(&plain), luma(&drawn));
    let middle = |img: &image::GrayImage| mean_columns(img, WIDTH / 2 - 20, WIDTH / 2 + 20);
    assert!(
        middle(&b) > middle(&a) + 30.0,
        "the window ({:.1}) is drawn only with the component ({:.1} without)",
        middle(&b),
        middle(&a)
    );
}
