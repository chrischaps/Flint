//! The physics view (#1770), end to end through `flint render --debug-mode
//! physics`: every collider drawn as lines in its body's colour over the
//! picture, the picture under them unchanged, and a word `--debug-mode`
//! doesn't know naming the view with its package. The renders skip
//! themselves on a machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A dark floor, a dynamic ball resting on it, a kinematic shelf and a
/// sensor: one body of each colour the view draws.
const STAGE: &str = r#"
[scene]
name = "Physics view"

[environment]
ambient_sky = [0.03, 0.03, 0.03]
ambient_ground = [0.02, 0.02, 0.02]
default_lights = false
shadows = false

[camera]
position = [0, 4, 7]
target = [0, 0.5, 0]

[entities.floor.transform]
position = [0, -0.25, 0]
[entities.floor.bounds]
min = [-3, -0.25, -2]
max = [3, 0.25, 2]
[entities.floor.material]
color = [0.05, 0.05, 0.05, 1.0]
[entities.floor.rigidbody]
body_type = "static"
[entities.floor.collider]
shape = "box"
size = [6, 0.5, 4]

[entities.ball.transform]
position = [-1.2, 0.5, 0]
[entities.ball.rigidbody]
body_type = "dynamic"
[entities.ball.collider]
shape = "sphere"
size = [1, 1, 1]

[entities.shelf.transform]
position = [1.4, 1.5, 0]
[entities.shelf.rigidbody]
body_type = "kinematic"
[entities.shelf.collider]
shape = "box"
size = [1.5, 0.2, 1]

[entities.gate.transform]
position = [0.2, 0.75, 0]
[entities.gate.rigidbody]
body_type = "static"
[entities.gate.collider]
shape = "box"
size = [0.4, 1.5, 0.4]
is_sensor = true
"#;

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_physics_view_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("view.scene.toml"), STAGE).unwrap();
    dir
}

fn render(dir: &Path, name: &str, extra: &[&str]) -> (Output, PathBuf) {
    let out = dir.join(format!("{name}.png"));
    let run = std::process::Command::new(FLINT)
        .arg("render")
        .arg(dir.join("view.scene.toml"))
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .args(["--width", &WIDTH.to_string()])
        .args(["--height", &HEIGHT.to_string()])
        .arg("--no-grid")
        .args(extra)
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    (run, out)
}

fn text(bytes: &[u8]) -> String {
    String::from_utf8_lossy(bytes).into_owned()
}

fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && text(&o.stderr).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", text(&o.stderr));
}

/// Whether `[r, g, b]` is near `want` (each channel within 40 levels).
fn near(p: [u8; 3], want: [u8; 3]) -> bool {
    p.iter()
        .zip(want)
        .all(|(a, b)| (*a as i32 - b as i32).abs() < 40)
}

#[test]
fn each_collider_is_drawn_in_its_bodys_colour_over_the_picture() {
    let dir = dir("colours");
    let (run, plain) = render(&dir, "plain", &[]);
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, viewed) = render(&dir, "viewed", &["--debug-mode", "physics"]);
    ok(&run);
    let said = text(&run.stdout);
    assert!(
        said.contains("physics view: 4 colliders on 2 static, 1 kinematic and 1 dynamic bodies"),
        "{said}"
    );

    let plain = image::open(&plain).unwrap().to_rgb8();
    let viewed = image::open(&viewed).unwrap().to_rgb8();
    let (mut changed, mut sky, mut orange, mut mint) = (0u32, 0u32, 0u32, 0u32);
    for (a, b) in plain.pixels().zip(viewed.pixels()) {
        if a == b {
            continue;
        }
        changed += 1;
        // The view's colours (display sRGB): static, kinematic, dynamic
        sky += u32::from(near(b.0, [86, 180, 233]));
        orange += u32::from(near(b.0, [230, 159, 0]));
        mint += u32::from(near(b.0, [124, 242, 154]));
    }
    let frame = WIDTH * HEIGHT;
    assert!(
        changed > 0 && changed < frame / 4,
        "lines, not a new picture: {changed}"
    );
    assert!(sky > 20, "the floor and the sensor in sky blue: {sky}");
    assert!(orange > 10, "the kinematic shelf in orange: {orange}");
    assert!(mint > 10, "the ball in mint: {mint}");
}

#[test]
fn a_word_debug_mode_doesnt_know_lists_the_physics_view_with_its_package() {
    let dir = dir("unknown");
    let (run, _) = render(&dir, "unknown", &["--debug-mode", "sparkles"]);
    assert!(!run.status.success());
    let err = text(&run.stderr);
    assert!(err.contains("unknown debug mode 'sparkles'"), "{err}");
    assert!(err.contains("wireframe-overlay"), "{err}");
    assert!(err.contains("physics (the physics package"), "{err}");
}

#[test]
fn the_player_takes_the_same_words() {
    // `--list-keys` brings the scene up with no window (a headless prepare),
    // so the flag's word is read and judged
    let dir = dir("player");
    let play = |word: &str| {
        std::process::Command::new(FLINT)
            .arg("play")
            .arg(dir.join("view.scene.toml"))
            .arg("--schemas")
            .arg(repo().join("schemas"))
            .args(["--debug-mode", word, "--list-keys"])
            .output()
            .expect("run flint")
    };
    for word in ["physics", "wireframe"] {
        let run = play(word);
        assert!(run.status.success(), "{word}: {}", text(&run.stderr));
    }
    let run = play("sparkles");
    assert!(!run.status.success());
    let err = text(&run.stderr);
    assert!(
        err.contains("--debug-mode: unknown debug mode 'sparkles'"),
        "{err}"
    );
    assert!(err.contains("physics (the physics package"), "{err}");
}
