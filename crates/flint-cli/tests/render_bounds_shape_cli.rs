//! `bounds.shape` (#1771), end to end through `flint render`: the same
//! `bounds` box drawn as a box, a sphere, a capsule and a cylinder, each
//! seen face on as a flat white silhouette, covers the area its outline
//! has, with a capsule's corners round where the box's and cylinder's are
//! square. An unknown shape is named and drawn as the box. They skip
//! themselves on a machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// A black stage and a camera 30 m back with a 10 degree field, so a metre
/// is about 34 pixels and the view nearly orthographic.
const STAGE: &str = r#"
[scene]
name = "Bounds shapes"

[environment]
default_lights = false
shadows = false
ambient_sky = [0, 0, 0]
ambient_ground = [0, 0, 0]

[camera]
position = [0, 0, 30]
target = [0, 0, 0]
fov = 10
"#;

/// A 1 x 3 x 1 m body, white and unlit, drawn as `shape`.
fn body(shape: Option<&str>) -> String {
    let shape = shape
        .map(|s| format!("shape = \"{s}\"\n"))
        .unwrap_or_default();
    format!(
        r#"
[entities.body.transform]
position = [0, 0, 0]

[entities.body.bounds]
min = [-0.5, -1.5, -0.5]
max = [0.5, 1.5, 0.5]
{shape}
[entities.body.material]
color = [1, 1, 1, 1]
unlit = true
"#
    )
}

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_bounds_shape_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
}

fn render(dir: &Path, name: &str, scene: &str) -> (Output, PathBuf) {
    let path = dir.join(format!("{name}.scene.toml"));
    std::fs::write(&path, format!("{STAGE}\n{scene}")).unwrap();
    let out = dir.join(format!("{name}.png"));
    let run = std::process::Command::new(FLINT)
        .arg("render")
        .arg(&path)
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .args(["--width", &WIDTH.to_string()])
        .args(["--height", &HEIGHT.to_string()])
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

fn ok(o: &Output) {
    assert!(o.status.success(), "flint failed: {}", stderr(o));
}

/// The silhouette: every pixel brighter than half.
fn lit(png: &Path) -> Vec<bool> {
    image::open(png)
        .unwrap()
        .to_luma8()
        .pixels()
        .map(|p| p.0[0] > 128)
        .collect()
}

fn coverage(mask: &[bool]) -> usize {
    mask.iter().filter(|l| **l).count()
}

/// The silhouette's rows: the first and last lit row, and how wide the
/// silhouette is on a row.
fn rows(mask: &[bool]) -> (usize, usize) {
    let lit_row = |y: usize| mask[y * WIDTH as usize..(y + 1) * WIDTH as usize].contains(&true);
    let top = (0..HEIGHT as usize).find(|y| lit_row(*y)).unwrap();
    let bottom = (0..HEIGHT as usize).rev().find(|y| lit_row(*y)).unwrap();
    (top, bottom)
}

fn width_at(mask: &[bool], y: usize) -> usize {
    coverage(&mask[y * WIDTH as usize..(y + 1) * WIDTH as usize])
}

#[test]
fn each_shape_fills_its_bounds_with_the_outline_it_has() {
    let dir = dir("outlines");
    let (run, unsaid) = render(&dir, "unsaid", &body(None));
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let mut masks = vec![("unsaid", lit(&unsaid))];
    for shape in ["box", "sphere", "capsule", "cylinder"] {
        let (run, png) = render(&dir, shape, &body(Some(shape)));
        ok(&run);
        let err = stderr(&run);
        assert!(!err.contains("bad-enum-value"), "{shape}: {err}");
        masks.push((shape, lit(&png)));
    }
    let mask = |name: &str| &masks.iter().find(|(n, _)| *n == name).unwrap().1;

    // `box` is what an unsaid shape draws, pixel for pixel
    assert_eq!(mask("unsaid"), mask("box"), "an unsaid shape is the box");

    let boxed = coverage(mask("box")) as f64;
    let (top, bottom) = rows(mask("box"));
    let full = width_at(mask("box"), (top + bottom) / 2);
    eprintln!("box: {boxed} px, rows {top}..{bottom}, {full} px wide");
    assert!(boxed > 3000.0, "the box draws: {boxed} px");

    // Face on, a 1 x 3 outline: an ellipse is pi/4 of its box, a capsule
    // (a 1 x 2 band and a 1 m disc) 0.928 of it and a cylinder all of it,
    // each a little under that since the box's front face is half a metre
    // nearer the camera
    for (shape, area, lo, hi) in [
        ("sphere", std::f64::consts::FRAC_PI_4, 0.72, 0.80),
        (
            "capsule",
            2.0 / 3.0 + std::f64::consts::PI / 12.0,
            0.86,
            0.94,
        ),
        ("cylinder", 1.0, 0.94, 1.0),
    ] {
        let share = coverage(mask(shape)) as f64 / boxed;
        eprintln!("{shape}: {share:.3} of the box (outline {area:.3})");
        assert!(
            (lo..=hi).contains(&share),
            "{shape} covers {share:.3} of the box, outside {lo}..{hi}"
        );
        // Every shape keeps the box's height and, at its middle, its width
        let (t, b) = rows(mask(shape));
        assert!(
            t.abs_diff(top) <= 2 && b.abs_diff(bottom) <= 2,
            "{shape}: rows {t}..{b}"
        );
        let mid = width_at(mask(shape), (top + bottom) / 2);
        assert!(
            mid.abs_diff(full) <= 2,
            "{shape}: {mid} px wide at its middle, the box {full}"
        );
    }

    // Two rows below the top: the box and the cylinder are square there,
    // the capsule's round cap is still narrow, and the sphere narrower
    let near_top = top + 2;
    let at = |shape: &str| width_at(mask(shape), near_top);
    eprintln!(
        "near the top: box {}, cylinder {}, capsule {}, sphere {}",
        at("box"),
        at("cylinder"),
        at("capsule"),
        at("sphere")
    );
    assert!(at("cylinder") + 3 >= at("box"));
    assert!(at("capsule") * 2 < at("box"), "a capsule's end is round");
    assert!(at("sphere") <= at("capsule"));
}

#[test]
fn an_unknown_shape_is_named_and_drawn_as_the_box() {
    let dir = dir("unknown");
    let (run, boxed) = render(&dir, "box", &body(None));
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, cone) = render(&dir, "cone", &body(Some("cone")));
    ok(&run);
    let err = stderr(&run);
    assert!(
        err.contains("bad-enum-value") && err.contains("bounds.shape"),
        "the unknown shape is named: {err}"
    );
    assert_eq!(lit(&boxed), lit(&cone), "and drawn as the box");
}
