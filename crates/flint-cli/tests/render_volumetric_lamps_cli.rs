//! Volumetric light from spot and point lights (#2312), end to end through
//! `flint render`, in a dark room with no sun: a spot's
//! `volumetric_intensity` draws a beam in the air, which its shadow map
//! stops under what stands in it; a point light's draws a glow; and
//! `volumetric_over_fog` lets a beam cut a dark fog that otherwise swallows
//! it. They skip themselves on a machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

/// A dark room with no floor in view and no directional light: a block held
/// in the air, the camera level with it from the side, and the medium on.
/// The lamps are the tests'.
const STAGE: &str = r#"
[scene]
name = "Lamps in the air"

[environment]
ambient_sky = [0.0, 0.0, 0.0]
ambient_ground = [0.0, 0.0, 0.0]

[camera]
position = [0, 2, 9]
target = [0, 2, 0]

[entities.block.transform]
position = [0.0, 2.5, 0.0]

[entities.block.bounds]
min = [-0.5, -0.5, -0.5]
max = [0.5, 0.5, 0.5]

[entities.block.material]
color = [0.5, 0.5, 0.5, 1.0]
roughness = 0.9

[post_process]
volumetric_enabled = true
volumetric_density = 5.0
volumetric_anisotropy = 0.0
bloom_enabled = false
ssao_enabled = false
"#;

/// A spot over the block, shining straight down through it.
fn spot(extra: &str) -> String {
    format!(
        r#"
[entities.lamp.transform]
position = [0.0, 5.5, 0.0]

[entities.lamp.light]
type = "spot"
direction = [0.0, -1.0, 0.0]
intensity = 40
range = 12
outer_angle_deg = 25
inner_angle_deg = 20
{extra}
"#
    )
}

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_volumetric_lamps_cli")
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

fn luma(png: &Path) -> image::GrayImage {
    image::open(png).unwrap().to_luma8()
}

/// The pixels `b` is brighter than `a` by more than `by`, with their mean
/// row; and the pixels it is darker by more than `by`, with theirs.
struct Moved {
    brighter: u32,
    brighter_row: f32,
    darker: u32,
    darker_row: f32,
}

fn moved(a: &Path, b: &Path, by: i32) -> Moved {
    let (a, b) = (luma(a), luma(b));
    let mut m = Moved {
        brighter: 0,
        brighter_row: 0.0,
        darker: 0,
        darker_row: 0.0,
    };
    for (x, y, pa) in a.enumerate_pixels() {
        let (pa, pb) = (pa.0[0] as i32, b.get_pixel(x, y).0[0] as i32);
        if pb > pa + by {
            m.brighter += 1;
            m.brighter_row += y as f32;
        }
        if pb + by < pa {
            m.darker += 1;
            m.darker_row += y as f32;
        }
    }
    m.brighter_row /= m.brighter.max(1) as f32;
    m.darker_row /= m.darker.max(1) as f32;
    m
}

#[test]
fn a_spots_beam_lights_the_air_with_no_sun_and_stops_at_what_it_hits() {
    let dir = dir("beam");
    let (run, dark) = render(&dir, "dark", &spot("cast_shadows = true"));
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, open) = render(
        &dir,
        "open",
        &spot("volumetric_intensity = 20\ncast_shadows = false"),
    );
    ok(&run);
    let (run, cast) = render(
        &dir,
        "cast",
        &spot("volumetric_intensity = 20\ncast_shadows = true"),
    );
    ok(&run);
    let frame = WIDTH * HEIGHT;

    // The beam: with no directional light in the scene the pass still runs,
    // and the air in the cone is lit where it was black
    let beam = moved(&dark, &open, 6);
    assert!(
        beam.brighter > frame / 20,
        "the beam lights {} of {frame} pixels",
        beam.brighter
    );

    // Its shadow: casting takes the air under the block out of the beam,
    // and only there. The camera is level with the block's middle (row
    // ~HEIGHT/2 - a little), so what darkens lies below the middle
    let shade = moved(&open, &cast, 6);
    assert!(
        shade.darker > frame / 100,
        "the block's shadow darkens {} of {frame} pixels of the beam",
        shade.darker
    );
    assert!(
        shade.darker_row > HEIGHT as f32 / 2.0,
        "the shadowed air lies under the block (mean row {}, of {HEIGHT})",
        shade.darker_row
    );
    assert!(
        shade.brighter < frame / 1000,
        "a shadow only takes light away ({} pixels brighter)",
        shade.brighter
    );
}

#[test]
fn a_point_lights_glow_lights_the_air_round_it() {
    let dir = dir("glow");
    let lamp = |extra: &str| {
        format!(
            r#"
[entities.lamp.transform]
position = [-2.0, 2.0, 0.0]

[entities.lamp.light]
type = "point"
intensity = 20
range = 6
{extra}
"#
        )
    };
    let (run, dark) = render(&dir, "dark", &lamp(""));
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, glow) = render(&dir, "glow", &lamp("volumetric_intensity = 20"));
    ok(&run);
    let m = moved(&dark, &glow, 6);
    assert!(
        m.brighter > WIDTH * HEIGHT / 20,
        "the glow lights {} pixels",
        m.brighter
    );
    assert_eq!(m.darker, 0, "a glow only adds light");
}

#[test]
fn over_fog_a_beam_cuts_a_dark_fog_that_otherwise_swallows_it() {
    let dir = dir("over_fog");
    // A far wall behind the beam, so the fog has a depth to darken to
    let lamp = spot(
        "volumetric_intensity = 20\n\n\
         [entities.wall.transform]\nposition = [0, 2, -6]\n\n\
         [entities.wall.bounds]\nmin = [-20, -10, -0.5]\nmax = [20, 10, 0.5]\n\n\
         [entities.wall.material]\ncolor = [0.2, 0.2, 0.2, 1.0]\n",
    );
    // The fog keys are flat [post_process] keys, so they go into the stage's
    // block (a second [post_process] table would be refused)
    let draw = |name: &str, over: bool| {
        let stage = STAGE.replace(
            "volumetric_enabled = true",
            &format!(
                "volumetric_enabled = true\nvolumetric_over_fog = {over}\n\
                 fog_enabled = true\nfog_color = [0.0, 0.0, 0.0]\nfog_density = 0.5\n\
                 fog_start = 0.0\nfog_end = 20.0"
            ),
        );
        assert!(stage.contains("volumetric_over_fog"));
        let path = dir.join(format!("{name}.scene.toml"));
        std::fs::write(&path, format!("{stage}\n{lamp}")).unwrap();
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
    };
    let (run, under) = draw("under", false);
    if no_gpu(&run) {
        return;
    }
    ok(&run);
    let (run, over) = draw("over", true);
    ok(&run);
    let m = moved(&under, &over, 6);
    assert!(
        m.brighter > WIDTH * HEIGHT / 50,
        "over the fog the beam shows on {} pixels more",
        m.brighter
    );
    assert_eq!(m.darker, 0, "drawing the shafts last takes nothing away");
}
