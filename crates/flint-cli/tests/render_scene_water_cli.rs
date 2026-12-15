//! Grass and the ocean under the scene's water (#2318), end to end through
//! `flint render`. #2313 put `water_absorption`, `water_surface` and the
//! caustics into the shared lighting, which grass and the ocean don't call:
//! they light themselves. These tests hold them to the same water. Each
//! renders a scene dry and wet and reads the frames back to linear light
//! (the composite's sRGB and ACES undone), so a pixel's wet over dry is what
//! the water left of the light that reached it. They skip themselves on a
//! machine without a GPU.

use std::path::{Path, PathBuf};
use std::process::Output;

const FLINT: &str = env!("CARGO_BIN_EXE_flint");

const WIDTH: u32 = 320;
const HEIGHT: u32 = 180;

/// No ambient light, so all of a pixel's light came down through the water;
/// no bloom or SSAO, so a pixel is its own light alone. The camera looks
/// down at the line x = 0: the meadow to its left over an unlit black floor
/// (so every lit pixel there is a blade's), a lit grey floor to its right.
const STAGE: &str = r#"
[scene]
name = "Scene water on grass"

[environment]
ambient_sky = [0.0, 0.0, 0.0]
ambient_ground = [0.0, 0.0, 0.0]
shadows = false

[post_process]
bloom_enabled = false
ssao_enabled = false

[camera]
position = [0, 6, 5]
target = [0, 0, 0]

[entities.soil.transform]
position = [0, -0.1, 0]

[entities.soil.bounds]
min = [-10, 0, -10]
max = [0, 0.1, 10]

[entities.soil.material]
color = [0.0, 0.0, 0.0, 1.0]
unlit = true

[entities.floor.transform]
position = [0, -0.1, 0]

[entities.floor.bounds]
min = [0, 0, -10]
max = [10, 0.1, 10]

[entities.floor.material]
color = [0.55, 0.55, 0.55, 1.0]
roughness = 1.0
metallic = 0.0
"#;

/// Short grass over the left half: a blade's tip is 0.15 m above the floor,
/// so the floor and the blades lie at one depth within a few percent of
/// what the water takes. Dense, so most of the half is blades.
const MEADOW: &str = r#"
[entities.meadow.transform]
position = [-10, 0, -10]

[entities.meadow.grass_ground]
mask = "white.png"
width = 10.0
depth = 20.0
"grass.density" = 60.0
"grass.blade_height" = 0.15
"grass.wind_strength" = 0.0
"#;

/// The sun straight overhead.
const SUN: &str = r#"
[entities.sun.light]
type = "directional"
direction = [0.0, 1.0, 0.0]
intensity = 2.5
"#;

/// The water: its surface 3 m over the floor, taking red first.
const WATER: &str = r#"
water_absorption = [0.25, 0.08, 0.04]
water_surface = 3.0
"#;

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn dir(name: &str) -> PathBuf {
    let dir = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("render_scene_water_cli")
        .join(name);
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    image::GrayImage::from_pixel(8, 8, image::Luma([255]))
        .save(dir.join("white.png"))
        .unwrap();
    dir
}

/// `scene`, with `environment` lines added to its `[environment]` table.
fn render(dir: &Path, name: &str, scene: &str, environment: &str) -> (Output, PathBuf) {
    let path = dir.join(format!("{name}.scene.toml"));
    let text = scene.replacen(
        "[environment]\n",
        &format!("[environment]\n{environment}\n"),
        1,
    );
    std::fs::write(&path, text).unwrap();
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

/// An sRGB level back to the composite's output, then through the inverse
/// of `tonemap.wgsl`'s ACES fit to the light it was made from.
fn linear(level: u8) -> f64 {
    let v = level as f64 / 255.0;
    let y = if v <= 0.04045 {
        v / 12.92
    } else {
        ((v + 0.055) / 1.055).powf(2.4)
    };
    // y = x(2.51x + 0.03) / (x(2.43x + 0.59) + 0.14), solved for x >= 0
    let a = 2.43 * y - 2.51;
    let b = 0.59 * y - 0.03;
    let c = 0.14 * y;
    (-b - (b * b - 4.0 * a * c).sqrt()) / (2.0 * a)
}

/// Each pixel's light, by channel.
fn light(png: &Path) -> Vec<[f64; 3]> {
    image::open(png)
        .unwrap()
        .to_rgb8()
        .pixels()
        .map(|p| [linear(p.0[0]), linear(p.0[1]), linear(p.0[2])])
        .collect()
}

/// Wet over dry, a list a channel, of the pixels below the horizon in the
/// left (grass) or right (floor) half, clear of the middle columns a blade
/// can lean across, and bright enough dry that 8 bits don't swamp the ratio.
fn ratios(dry: &[[f64; 3]], wet: &[[f64; 3]], left: bool) -> [Vec<f64>; 3] {
    let mut out: [Vec<f64>; 3] = Default::default();
    for (i, (d, w)) in dry.iter().zip(wet).enumerate() {
        let (x, y) = (i as u32 % WIDTH, i as u32 / WIDTH);
        let side = if left {
            x < WIDTH / 2 - 12
        } else {
            x >= WIDTH / 2 + 12
        };
        if y < HEIGHT / 4 || !side {
            continue;
        }
        if d.iter().all(|&c| c > 0.02) {
            for c in 0..3 {
                out[c].push(w[c] / d[c]);
            }
        }
    }
    out
}

fn median(v: &[f64]) -> f64 {
    let mut v = v.to_vec();
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

fn spread(v: &[f64]) -> f64 {
    let mean = v.iter().sum::<f64>() / v.len() as f64;
    (v.iter().map(|x| (x - mean).powi(2)).sum::<f64>() / v.len() as f64).sqrt()
}

/// The issue's done-when: a grass blade and the floor beside it at one depth
/// take the same tint. Before #2318 the blades' wet over dry was 1 in every
/// channel (the sun reached them untinted) while the floor's was what 3 m of
/// water leaves, 0.47 / 0.79 / 0.89.
#[test]
fn the_sun_on_grass_under_water_is_tinted_as_the_floor_beside_it() {
    let dir = dir("sun");
    let scene = format!("{STAGE}\n{MEADOW}\n{SUN}");
    let (dry, dry_png) = render(&dir, "dry", &scene, "");
    if no_gpu(&dry) {
        return;
    }
    ok(&dry);
    let (wet, wet_png) = render(&dir, "wet", &scene, WATER);
    ok(&wet);
    let (dry, wet) = (light(&dry_png), light(&wet_png));
    let grass = ratios(&dry, &wet, true);
    let floor = ratios(&dry, &wet, false);
    assert!(
        grass[0].len() > 1000 && floor[0].len() > 1000,
        "too few lit pixels: grass {}, floor {}",
        grass[0].len(),
        floor[0].len()
    );
    for (c, name) in ["red", "green", "blue"].iter().enumerate() {
        let (g, f) = (median(&grass[c]), median(&floor[c]));
        let expected = (-[0.25, 0.08, 0.04][c] * 3.0_f64).exp();
        assert!(
            (f - expected).abs() < 0.04,
            "{name}: the floor kept {f:.3} of the sun, 3 m of water leaves {expected:.3}"
        );
        // The blades stand up to 0.15 m nearer the surface than the floor
        assert!(
            (g / f - 1.0).abs() < 0.06,
            "{name}: the grass kept {g:.3} of the sun, the floor beside it {f:.3}"
        );
    }

    // And the caustics net the grass as they net the floor
    let (net, net_png) = render(
        &dir,
        "net",
        &scene,
        &format!("{WATER}\ncaustics = 1.0\ncaustics_scale = 1.5"),
    );
    ok(&net);
    let net = light(&net_png);
    let still = ratios(&dry, &wet, true);
    let netted = ratios(&dry, &net, true);
    let (before, after) = (spread(&still[1]), spread(&netted[1]));
    assert!(
        after > before * 2.0 && after > 0.05,
        "the caustics should break up the light on the grass: spread {before:.3} without, {after:.3} with"
    );
}

/// A lantern among the blades under water reaches them as it reaches a
/// mesh: red lost first over the distance (`local_lights.wgsl`'s
/// `water_reach`). Before #2318 its light on the grass was the same wet and
/// dry.
#[test]
fn a_lantern_on_grass_under_water_loses_its_red_on_the_way() {
    let dir = dir("lantern");
    let lantern = r#"
[entities.lantern.transform]
position = [-2.0, 1.0, 0.0]

[entities.lantern.light]
type = "point"
color = [1.0, 1.0, 1.0]
intensity = 12.0
range = 8.0
"#;
    // No sun: the lantern is the only light
    let scene = format!("{STAGE}\n{MEADOW}\n{lantern}");
    let (dry, dry_png) = render(&dir, "dry", &scene, "");
    if no_gpu(&dry) {
        return;
    }
    ok(&dry);
    let (wet, wet_png) = render(&dir, "wet", &scene, WATER);
    ok(&wet);
    let grass = ratios(&light(&dry_png), &light(&wet_png), true);
    assert!(
        grass[0].len() > 500,
        "too few lit blades: {}",
        grass[0].len()
    );
    let (red, blue) = (median(&grass[0]), median(&grass[2]));
    assert!(
        red < 0.85 && red < blue - 0.15,
        "under water the lantern's light on the grass should lose red first: red {red:.3}, blue {blue:.3} of it left"
    );
}

/// The sea's lit surface under a higher water surface takes the sun's tint
/// as a mesh would (#2318): red only taken here, so the red falls and green
/// and blue stay.
#[test]
fn the_sun_on_a_sea_under_the_water_surface_is_tinted() {
    let dir = dir("sea");
    let scene = r#"
[scene]
name = "A sea under the water"

[environment]
ambient_sky = [0.0, 0.0, 0.0]
ambient_ground = [0.0, 0.0, 0.0]
shadows = false

[post_process]
bloom_enabled = false
ssao_enabled = false

[camera]
position = [0, 3, 8]
target = [0, 0, 0]

[entities.sun.light]
type = "directional"
direction = [0.3, 1.0, 0.2]
intensity = 2.0

[entities.sea.ocean]
seed = 3
amplitude = 0.12
wavelength_min = 0.8
wavelength_max = 6.0
"#;
    let (dry, dry_png) = render(&dir, "dry", scene, "");
    if no_gpu(&dry) {
        return;
    }
    ok(&dry);
    let (wet, wet_png) = render(
        &dir,
        "wet",
        scene,
        "water_absorption = [0.4, 0.0, 0.0]\nwater_surface = 3.0",
    );
    ok(&wet);
    let mean = |png: &Path, c: usize| {
        let image = image::open(png).unwrap().to_rgb8();
        let below: Vec<f64> = image
            .enumerate_pixels()
            .filter(|(_, y, _)| *y >= HEIGHT / 2)
            .map(|(_, _, p)| p.0[c] as f64)
            .collect();
        below.iter().sum::<f64>() / below.len() as f64
    };
    let red = mean(&dry_png, 0) - mean(&wet_png, 0);
    let green = (mean(&dry_png, 1) - mean(&wet_png, 1)).abs();
    let blue = (mean(&dry_png, 2) - mean(&wet_png, 2)).abs();
    assert!(
        red > 4.0 && green < 1.0 && blue < 1.0,
        "the water over the sea should take its red alone: red fell {red:.2} levels, green moved {green:.2}, blue {blue:.2}"
    );
}
