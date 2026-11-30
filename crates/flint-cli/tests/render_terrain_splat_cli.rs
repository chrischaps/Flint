//! The terrain draws the blend its splat map stores (#1835). The splat was
//! uploaded as sRGB colour with a repeating sampler, so the shader blended
//! by decoded weights (0.25 / 0.75 drew as 0.09 / 0.91) and a texel within
//! half a texel of the map's edge reached across to the opposite edge. It
//! is a weights map now (`MapKind::Weights`): read as stored, held at its
//! edges, as `terrain_surface` reads it (#1819).
//!
//! Each test draws a flat 32 m terrain in the unlit debug view (the splat's
//! albedo), layer 0 white and the rest black, with no post effects, so a
//! pixel is layer 0's weight there through the frame's ACES curve
//! (`tonemap.wgsl`: white shows 0.80). Skips without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");
/// Odd, so the middle pixel is the camera's target.
const SIZE: u32 = 33;
/// The splat map's side in texels: each 8 m of the 32 m terrain.
const TEXELS: u32 = 4;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// A project of its own: a flat heightmap, the splat `texel(x, z)` makes,
/// layer 0 white and the others black.
fn project(name: &str, texel: impl Fn(u32, u32) -> [u8; 4]) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_terrain_splat_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(dir.join("scripts")).unwrap();
    image::GrayImage::from_pixel(9, 9, image::Luma([0]))
        .save(dir.join("height.png"))
        .unwrap();
    image::RgbaImage::from_fn(TEXELS, TEXELS, |x, z| image::Rgba(texel(x, z)))
        .save(dir.join("splat.png"))
        .unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([255, 255, 255, 255]))
        .save(dir.join("white.png"))
        .unwrap();
    image::RgbaImage::from_pixel(4, 4, image::Rgba([0, 0, 0, 255]))
        .save(dir.join("black.png"))
        .unwrap();
    dir
}

/// The terrain seen from 1.5 m over (x, z), looking down at it, with a
/// script printing `terrain_surface`'s layer 0 weight there.
fn scene(x: f32, z: f32) -> String {
    format!(
        r#"
[scene]
name = "Splat Weights"

[camera]
position = [{x:?}, 1.5, {z1:?}]
target = [{x:?}, 0.0, {z:?}]
fov = 40.0

[environment]
default_lights = false

[entities.ground]
archetype = "terrain"
[entities.ground.transform]
position = [-16.0, 0.0, -16.0]
[entities.ground.terrain]
heightmap = "height.png"
splat_map = "splat.png"
layer0_texture = "white.png"
layer1_texture = "black.png"
layer2_texture = "black.png"
layer3_texture = "black.png"
width = 32.0
depth = 32.0
height_scale = 1.0
chunk_resolution = 8

[entities.probe.script]
source = "probe.rhai"
"#,
        z1 = z + 0.5,
    )
}

/// Draw the unlit view from over (x, z): the frame, and what
/// `terrain_surface(x, z)` said its layer 0 weight was. `None` without a GPU.
fn drawn(dir: &Path, name: &str, x: f32, z: f32) -> Option<(image::RgbaImage, f64)> {
    std::fs::write(
        dir.join("scripts/probe.rhai"),
        format!(
            "fn on_update() {{\n    let s = terrain_surface({x:?}, {z:?});\n    \
             print(`surface ${{s.weights[0]}}`);\n}}\n"
        ),
    )
    .unwrap();
    let path = dir.join(format!("{name}.scene.toml"));
    std::fs::write(&path, scene(x, z)).unwrap();
    let out = dir.join(format!("{name}.png"));
    let run = std::process::Command::new(FLINT)
        .arg("render")
        .arg(&path)
        .arg("--schemas")
        .arg(repo().join("schemas"))
        .arg("--schemas")
        .arg(repo().join("packages/terrain/schemas"))
        .args(["--width", &SIZE.to_string(), "--height", &SIZE.to_string()])
        .args(["--debug-mode", "unlit", "--no-postprocess", "--no-grid"])
        .args(["--scripts", "--time", "0.1"])
        .arg("-o")
        .arg(&out)
        .output()
        .expect("run flint");
    if no_gpu(&run) {
        return None;
    }
    let err = stderr(&run);
    assert!(run.status.success(), "{name}: {err}");
    let said = plain(&err);
    let read = said
        .lines()
        .filter_map(|l| l.split("surface ").nth(1))
        .next_back()
        .and_then(|v| v.split_whitespace().next())
        .unwrap_or_else(|| panic!("{name}: the probe never printed: {said}"));
    let read = read
        .parse()
        .unwrap_or_else(|e| panic!("{name}: the probe printed {read:?}: {e}"));
    Some((image::open(out).unwrap().to_rgba8(), read))
}

fn stderr(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// `text` without its terminal colours (ESC [ ... m).
fn plain(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars();
    while let Some(c) = chars.next() {
        if c == '\u{1b}' {
            for c in chars.by_ref() {
                if c == 'm' {
                    break;
                }
            }
        } else {
            out.push(c);
        }
    }
    out
}

fn no_gpu(o: &Output) -> bool {
    let missing = !o.status.success() && stderr(o).contains("headless render context");
    if missing {
        eprintln!("no GPU adapter: skipped");
    }
    missing
}

/// A pixel's linear light: its red level through the sRGB curve.
fn linear(p: &image::Rgba<u8>) -> f64 {
    let c = p[0] as f64 / 255.0;
    if c <= 0.04045 {
        c / 12.92
    } else {
        ((c + 0.055) / 1.055).powf(2.4)
    }
}

/// What the frame shows of a layer 0 weight `w`: `aces_filmic`, as
/// `tonemap.wgsl` writes it.
fn shown(w: f64) -> f64 {
    let (a, b, c, d, e) = (2.51, 0.03, 2.43, 0.59, 0.14);
    ((w * (a * w + b)) / (w * (c * w + d) + e)).clamp(0.0, 1.0)
}

/// Every pixel's linear light, middle first.
fn lights(image: &image::RgbaImage) -> (f64, Vec<f64>) {
    let mid = linear(image.get_pixel(SIZE / 2, SIZE / 2));
    (mid, image.pixels().map(linear).collect())
}

/// One level of an 8-bit sRGB frame is under 0.005 of linear light at
/// these levels; a weight read as sRGB is shown 0.2 off at 0.25.
const NEAR: f64 = 0.01;

#[test]
fn an_uneven_mix_draws_the_weights_the_map_stores() {
    // 64 / 255 of layer 0, 191 / 255 of layer 1, everywhere
    let dir = project("uneven", |_, _| [64, 191, 0, 0]);
    let Some((frame, read)) = drawn(&dir, "uneven", 0.0, 0.0) else {
        return;
    };
    let stored = 64.0 / 255.0;
    assert!((read - stored).abs() < 1e-6, "terrain_surface read {read}");
    let (_, all) = lights(&frame);
    let want = shown(stored);
    for (i, got) in all.iter().enumerate() {
        assert!(
            (got - want).abs() < NEAR,
            "pixel {i} shows {got:.4}; the map's {stored:.4} of layer 0 shows {want:.4} \
             (read as sRGB it was 0.09, shown {:.4})",
            shown(0.09)
        );
    }
}

#[test]
fn the_maps_edges_do_not_bleed_into_each_other() {
    // Layer 0 down the left half, layer 1 down the right: a repeating
    // sampler mixed each edge's half texel with the other side's
    let dir = project("edges", |x, _| {
        if x < TEXELS / 2 {
            [255, 0, 0, 0]
        } else {
            [0, 255, 0, 0]
        }
    });
    // 1.5 m in from each edge: inside the edge texel's outer half (4 m)
    for (name, x, want) in [("left", -14.5, 1.0), ("right", 14.5, 0.0)] {
        let Some((frame, read)) = drawn(&dir, name, x, 0.0) else {
            return;
        };
        assert_eq!(read, want, "{name}: terrain_surface read {read}");
        let (_, all) = lights(&frame);
        let worst = all
            .iter()
            .map(|l| (l - shown(want)).abs())
            .fold(0.0f64, f64::max);
        assert!(
            worst < NEAR,
            "{name} edge: a pixel {worst:.4} off layer 0's {want}: the far edge bled in"
        );
    }
}

#[test]
fn terrain_surface_and_the_drawn_blend_agree_at_texel_centres() {
    // A different mix in every texel, layer 0 and 1 summing to one
    let weight = |x: u32, z: u32| (16 + 60 * x + 13 * z) as u8;
    let dir = project("centres", |x, z| {
        let w = weight(x, z);
        [w, 255 - w, 0, 0]
    });
    let centre = |i: u32| -16.0 + (i as f32 + 0.5) * 32.0 / TEXELS as f32;
    for (tx, tz) in [(0, 0), (1, 2), (2, 1), (3, 3)] {
        let name = format!("texel_{tx}_{tz}");
        let Some((frame, read)) = drawn(&dir, &name, centre(tx), centre(tz)) else {
            return;
        };
        let stored = weight(tx, tz) as f64 / 255.0;
        assert!(
            (read - stored).abs() < 1e-6,
            "{name}: terrain_surface read {read}, the texel stores {stored}"
        );
        let (mid, _) = lights(&frame);
        assert!(
            (mid - shown(read)).abs() < NEAR,
            "{name}: shows {mid:.4}; terrain_surface's {read:.4} of layer 0 shows {:.4}",
            shown(read)
        );
    }
}
